use std::collections::BTreeSet;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Instant;

use gatehouse_wire::{EgressTrafficDecision, EgressTrafficEvent, ServiceProtocol};
use uuid::Uuid;

use super::mux::TunnelStreamIo;
use crate::http::{
    ForwardTarget, UpstreamDialSpec, dial_upstream, sanitize_telemetry_host,
    sanitize_telemetry_reason, serve_connect_tunnel, serve_decrypted_http,
};
use crate::policy::{EgressEvalInput, EgressEvalOutcome, EvalMethod};
use crate::resolver::{EgressResolver, resolve_and_pin};
use crate::socks5::serve_socks5_connection;
use crate::ssh::serve_ssh_agent_connection;
use crate::{EgressEngine, EgressError, EgressSessionContext, TunnelProtocol};

#[allow(clippy::too_many_arguments)]
pub(super) async fn dispatch_stream(
    stream: TunnelStreamIo,
    protocol: TunnelProtocol,
    target_host: &str,
    target_port: u16,
    engine: Arc<EgressEngine>,
    ctx: Arc<EgressSessionContext>,
    resolver: Arc<dyn EgressResolver>,
    host_ips: Arc<BTreeSet<IpAddr>>,
) -> Result<(), EgressError> {
    match protocol {
        TunnelProtocol::HttpConnect => {
            serve_connect_tunnel(
                stream,
                engine,
                ctx,
                resolver,
                &host_ips,
                target_host,
                target_port,
            )
            .await
        }
        TunnelProtocol::PlainHttp => {
            let (resolved_ips, pinned_addrs) = {
                let pol = ctx.policy.read().await;
                resolve_and_pin(
                    resolver.as_ref(),
                    &pol,
                    target_host,
                    target_port,
                    ServiceProtocol::Http,
                    &host_ips,
                )
                .await?
            };
            let target = ForwardTarget {
                host: target_host.to_ascii_lowercase(),
                port: target_port,
                is_tls: false,
                resolved_ips,
                pinned_addrs,
            };
            serve_decrypted_http(stream, engine, ctx, target).await
        }
        TunnelProtocol::Socks5 => {
            if !ctx.policy.read().await.is_socks5_enabled() {
                return Err(EgressError::Denied(
                    "SOCKS5 proxy is disabled by policy".into(),
                ));
            }
            serve_socks5_connection(stream, engine, ctx, resolver, host_ips, None).await
        }
        TunnelProtocol::SshAgent => serve_ssh_agent_connection(stream, engine, ctx).await,
        TunnelProtocol::TcpTunnel => {
            serve_tcp_tunnel(
                stream,
                target_host,
                target_port,
                engine,
                ctx,
                resolver,
                &host_ips,
            )
            .await
        }
    }
}

/// Relays a policy-checked TCP or Git SSH tunnel stream without bypassing explicit `GitSsh` Deny.
#[allow(clippy::too_many_lines)]
async fn serve_tcp_tunnel(
    mut stream: TunnelStreamIo,
    host: &str,
    port: u16,
    engine: Arc<EgressEngine>,
    ctx: Arc<EgressSessionContext>,
    resolver: Arc<dyn EgressResolver>,
    host_ips: &BTreeSet<IpAddr>,
) -> Result<(), EgressError> {
    let started = Instant::now();
    let host_lower = host.to_ascii_lowercase();
    let (resolved_ips, pinned_addrs) = {
        let pol = ctx.policy.read().await;
        resolve_and_pin(
            resolver.as_ref(),
            &pol,
            &host_lower,
            port,
            ServiceProtocol::GitSsh,
            host_ips,
        )
        .await?
    };
    let (allowed, matched_proto, proxy) = {
        let pol = ctx.policy.read().await;
        let eval_ssh = pol.evaluate(&EgressEvalInput {
            host: &host_lower,
            port,
            protocol: ServiceProtocol::GitSsh,
            method: EvalMethod::NotApplicable,
            raw_path: None,
            resolved_ips: &resolved_ips,
            ssh_user: None,
            ssh_key_purpose: None,
        });
        // Never fall back from an explicit/legacy GitSsh Deny rule to generic Tcp.
        let (eval, proto) = match &eval_ssh {
            EgressEvalOutcome::Deny {
                rule_id: None,
                reason,
                ..
            } if reason == "denied by default" => (
                pol.evaluate(&EgressEvalInput {
                    host: &host_lower,
                    port,
                    protocol: ServiceProtocol::Tcp,
                    method: EvalMethod::NotApplicable,
                    raw_path: None,
                    resolved_ips: &resolved_ips,
                    ssh_user: None,
                    ssh_key_purpose: None,
                }),
                ServiceProtocol::Tcp,
            ),
            _ => (eval_ssh, ServiceProtocol::GitSsh),
        };
        match eval {
            EgressEvalOutcome::Allow { upstream_proxy, .. }
            | EgressEvalOutcome::InterceptAndInject { upstream_proxy, .. } => {
                (true, proto, upstream_proxy)
            }
            _ => (false, proto, None),
        }
    };
    if !allowed {
        return Err(EgressError::Denied(format!(
            "TCP/GitSsh tunnel to {host_lower}:{port} denied by policy"
        )));
    }
    let mut upstream = dial_upstream(&UpstreamDialSpec {
        session_id: ctx.session_id,
        target_host: &host_lower,
        target_port: port,
        pinned_addrs: &pinned_addrs,
        use_tls: false,
        alpn_protocols: Vec::new(),
        session_ca_pems: &ctx.upstream_ca_pems,
        rule_ca_pem: None,
        upstream_proxy: proxy.as_ref(),
        secrets: engine.secrets().as_ref(),
    })
    .await?;
    let (sent, recvd) = tokio::io::copy_bidirectional(&mut stream, &mut upstream)
        .await
        .unwrap_or((0, 0));
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(1, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
    engine
        .sink()
        .record(EgressTrafficEvent {
            event_id: Uuid::now_v7().to_string(),
            session_id: ctx.session_id,
            timestamp_unix_ms: ts.max(1),
            host: sanitize_telemetry_host(&host_lower),
            port: port.max(1),
            protocol: matched_proto,
            method: None,
            path: None,
            decision: EgressTrafficDecision::Allowed,
            matched_rule_id: None,
            matched_rule_label: None,
            credential_slot: None,
            status_code: None,
            bytes_sent: sent,
            bytes_received: recvd,
            latency_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            reason: sanitize_telemetry_reason(Some("TCP tunnel".into())),
            ssh_user: None,
            ssh_key_fingerprint: None,
            placement: ctx.placement,
        })
        .await;
    Ok(())
}
