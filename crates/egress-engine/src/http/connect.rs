use std::collections::BTreeSet;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Instant;

use gatehouse_wire::{EgressTrafficDecision, NetworkPromptOutcome, ServiceProtocol};
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as AutoHttpBuilder;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio_rustls::TlsAcceptor;

use super::authority::install_session_allow_rule;
use super::connect_parse::{
    emit_connect_event, is_proxy_auth_valid, parse_connect_authority, read_http_head,
};
use super::forward::{ForwardTarget, forward_http_request};
use super::sni::{PrefixedStream, read_and_verify_client_hello};
use super::upstream_proxy::{UpstreamDialSpec, dial_upstream};
use crate::policy::EgressEvalOutcome;
use crate::resolver::{EgressResolver, resolve_and_pin};
use crate::{EgressEngine, EgressError, EgressSessionContext, PromptDecisionRequest};

/// Serves an incoming HTTP/HTTPS proxy stream (TCP or Tier 2 tunnel stream).
pub async fn serve_proxy_connection<S>(
    mut stream: S,
    engine: Arc<EgressEngine>,
    ctx: Arc<EgressSessionContext>,
    resolver: Arc<dyn EgressResolver>,
    host_ips: Arc<BTreeSet<IpAddr>>,
    expected_basic_auth: Option<Arc<String>>,
) -> Result<(), EgressError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let head = read_http_head(&mut stream).await?;
    let mut headers_buf = [httparse::EMPTY_HEADER; 64];
    let mut parsed = httparse::Request::new(&mut headers_buf);
    let status = parsed
        .parse(&head.head_bytes)
        .map_err(|_| EgressError::InvalidRequest("malformed HTTP proxy request".into()))?;
    if !status.is_complete() {
        return Err(EgressError::InvalidRequest(
            "incomplete HTTP proxy request".into(),
        ));
    }

    if let Some(expected) = expected_basic_auth.as_deref()
        && !is_proxy_auth_valid(parsed.headers, expected)
    {
        let _ = stream
            .write_all(
                b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"mochiba\"\r\nContent-Length: 0\r\n\r\n",
            )
            .await;
        return Ok(());
    }

    let method = parsed.method.unwrap_or("");
    let raw_target = parsed.path.unwrap_or("");

    if method.eq_ignore_ascii_case("CONNECT") {
        let Some((host, port)) = parse_connect_authority(raw_target) else {
            let _ = stream
                .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n")
                .await;
            return Ok(());
        };
        let prefixed = PrefixedStream::new(head.leftover, stream);
        return serve_connect_tunnel(prefixed, engine, ctx, resolver, &host_ips, &host, port).await;
    }

    let Ok(uri) = raw_target.parse::<http::Uri>() else {
        let _ = stream
            .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n")
            .await;
        return Ok(());
    };
    let Some(host) = uri.host().map(str::to_ascii_lowercase) else {
        let _ = stream
            .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n")
            .await;
        return Ok(());
    };
    let port = uri.port_u16().unwrap_or(80);
    let (resolved_ips, pinned_addrs) = {
        let pol = ctx.policy.read().await;
        resolve_and_pin(
            resolver.as_ref(),
            &pol,
            &host,
            port,
            ServiceProtocol::Http,
            &host_ips,
        )
        .await?
    };
    let target = ForwardTarget {
        host,
        port,
        is_tls: false,
        resolved_ips,
        pinned_addrs,
    };
    let mut replay = head.head_bytes;
    replay.extend_from_slice(&head.leftover);
    serve_decrypted_http(PrefixedStream::new(replay, stream), engine, ctx, target).await
}

/// Handles an already-accepted CONNECT tunnel (used by both Tier 1 proxy and Tier 2 tunnel).
#[allow(clippy::too_many_lines)]
pub async fn serve_connect_tunnel<S>(
    mut stream: S,
    engine: Arc<EgressEngine>,
    ctx: Arc<EgressSessionContext>,
    resolver: Arc<dyn EgressResolver>,
    host_ips: &BTreeSet<IpAddr>,
    host: &str,
    port: u16,
) -> Result<(), EgressError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let started = Instant::now();
    let host_lower = host.to_ascii_lowercase();
    let (resolved_ips, pinned_addrs) = {
        let pol = ctx.policy.read().await;
        match resolve_and_pin(
            resolver.as_ref(),
            &pol,
            &host_lower,
            port,
            ServiceProtocol::Https,
            host_ips,
        )
        .await
        {
            Ok(pair) => pair,
            Err(err) => {
                let _ = stream
                    .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n")
                    .await;
                emit_connect_event(
                    &engine,
                    &ctx,
                    &host_lower,
                    port,
                    EgressTrafficDecision::Denied,
                    None,
                    None,
                    0,
                    0,
                    started,
                    Some(err.to_string()),
                )
                .await;
                return Ok(());
            }
        }
    };

    let (eval, intercept, policy_id, policy_rev, upstream_proxy) = {
        let pol = ctx.policy.read().await;
        let eval = pol.is_connect_permitted(&host_lower, port, &resolved_ips);
        (
            eval,
            pol.is_tls_interception_required(),
            pol.policy().id.clone(),
            pol.policy().revision,
            pol.policy().upstream_proxy.clone(),
        )
    };

    match eval {
        EgressEvalOutcome::Deny {
            rule_id,
            rule_label,
            reason,
            ..
        } => {
            let _ = stream
                .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n")
                .await;
            emit_connect_event(
                &engine,
                &ctx,
                &host_lower,
                port,
                EgressTrafficDecision::Denied,
                rule_id,
                rule_label,
                0,
                0,
                started,
                Some(reason),
            )
            .await;
            return Ok(());
        }
        EgressEvalOutcome::Prompt {
            rule_id,
            rule_label,
            reason,
            ..
        } => {
            let outcome = if let Some(decider) = engine.prompts() {
                decider
                    .decide(PromptDecisionRequest {
                        session_id: ctx.session_id,
                        host: host_lower.clone(),
                        port,
                        protocol: ServiceProtocol::Https,
                        resolved_addresses: resolved_ips.iter().map(ToString::to_string).collect(),
                        policy_id,
                        policy_revision: policy_rev,
                        policy_label: ctx.policy_label.clone(),
                        method: Some("CONNECT".into()),
                        path: None,
                        git_host_alias: None,
                    })
                    .await
                    .ok()
            } else {
                None
            };
            match outcome {
                Some(NetworkPromptOutcome::AllowOnce) => {}
                Some(NetworkPromptOutcome::AllowSession) => {
                    install_session_allow_rule(&ctx, &host_lower, port, ServiceProtocol::Https)
                        .await;
                }
                _ => {
                    let _ = stream
                        .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n")
                        .await;
                    emit_connect_event(
                        &engine,
                        &ctx,
                        &host_lower,
                        port,
                        EgressTrafficDecision::Denied,
                        rule_id,
                        rule_label,
                        0,
                        0,
                        started,
                        Some(format!("CONNECT prompt rejected: {reason}")),
                    )
                    .await;
                    return Ok(());
                }
            }
        }
        EgressEvalOutcome::Allow { .. } | EgressEvalOutcome::InterceptAndInject { .. } => {}
    }

    stream
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .await?;
    stream.flush().await?;

    let client_hello = read_and_verify_client_hello(&mut stream, &host_lower).await?;
    let prefixed = PrefixedStream::new(client_hello, stream);

    if intercept {
        let ca = ctx
            .session_ca
            .as_ref()
            .ok_or_else(|| EgressError::Tls("session CA missing for TLS interception".into()))?;
        let server_cfg = ca.leaf_server_config(&host_lower)?;
        let tls_stream = TlsAcceptor::from(server_cfg)
            .accept(prefixed)
            .await
            .map_err(|err| EgressError::Tls(format!("client TLS accept failed: {err}")))?;
        let target = ForwardTarget {
            host: host_lower,
            port,
            is_tls: true,
            resolved_ips,
            pinned_addrs,
        };
        serve_decrypted_http(tls_stream, engine, ctx, target).await
    } else {
        let mut upstream = dial_upstream(&UpstreamDialSpec {
            session_id: ctx.session_id,
            target_host: &host_lower,
            target_port: port,
            pinned_addrs: &pinned_addrs,
            use_tls: false,
            alpn_protocols: Vec::new(),
            session_ca_pems: &ctx.upstream_ca_pems,
            rule_ca_pem: None,
            upstream_proxy: upstream_proxy.as_ref(),
            secrets: engine.secrets().as_ref(),
        })
        .await?;
        let mut client = prefixed;
        let (sent, recvd) = tokio::io::copy_bidirectional(&mut client, &mut upstream)
            .await
            .unwrap_or((0, 0));
        emit_connect_event(
            &engine,
            &ctx,
            &host_lower,
            port,
            EgressTrafficDecision::Allowed,
            None,
            None,
            sent,
            recvd,
            started,
            Some("TLS passthrough".into()),
        )
        .await;
        Ok(())
    }
}

/// Serves HTTP/1.1 and HTTP/2 over an established TLS or plain stream.
pub async fn serve_decrypted_http<S>(
    stream: S,
    engine: Arc<EgressEngine>,
    ctx: Arc<EgressSessionContext>,
    target: ForwardTarget,
) -> Result<(), EgressError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let builder = AutoHttpBuilder::new(TokioExecutor::new());
    let svc = service_fn(move |req| {
        let engine = Arc::clone(&engine);
        let ctx = Arc::clone(&ctx);
        let target = target.clone();
        async move { forward_http_request(engine, ctx, target, req).await }
    });
    builder
        .serve_connection_with_upgrades(TokioIo::new(stream), svc)
        .await
        .map_err(|err| EgressError::Upstream(format!("HTTP connection error: {err}")))
}
