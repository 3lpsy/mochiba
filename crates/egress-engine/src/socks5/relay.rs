use std::collections::BTreeSet;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Instant;

use gatehouse_wire::{
    EgressTrafficDecision, EgressTrafficEvent, NetworkPromptOutcome, ServiceProtocol,
};
use tokio::io::{AsyncRead, AsyncWrite};
use uuid::Uuid;

use super::protocol::{
    REP_HOST_UNREACHABLE, REP_NOT_ALLOWED, REP_SUCCEEDED, handshake_socks5, write_socks5_reply,
};
use crate::http::{
    UpstreamDialSpec, dial_upstream, install_session_allow_rule, sanitize_telemetry_host,
    sanitize_telemetry_reason,
};
use crate::policy::{EgressEvalInput, EgressEvalOutcome, EvalMethod};
use crate::resolver::{EgressResolver, resolve_and_pin};
use crate::{EgressEngine, EgressError, EgressSessionContext, PromptDecisionRequest};

/// Serves one SOCKS5 TCP connection (Tier 1 direct listener or Tier 2 tunnel stream).
#[allow(clippy::too_many_lines)]
pub async fn serve_socks5_connection<S>(
    mut stream: S,
    engine: Arc<EgressEngine>,
    ctx: Arc<EgressSessionContext>,
    resolver: Arc<dyn EgressResolver>,
    host_ips: Arc<BTreeSet<IpAddr>>,
    expected_user_pass: Option<(String, String)>,
) -> Result<(), EgressError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let started = Instant::now();
    let creds_ref = expected_user_pass
        .as_ref()
        .map(|(u, p)| (u.as_str(), p.as_str()));
    let req = handshake_socks5(&mut stream, creds_ref).await?;

    let (resolved_ips, pinned_addrs) = {
        let pol = ctx.policy.read().await;
        match resolve_and_pin(
            resolver.as_ref(),
            &pol,
            &req.host,
            req.port,
            ServiceProtocol::Socks5,
            &host_ips,
        )
        .await
        {
            Ok(pair) => pair,
            Err(err) => {
                let _ = write_socks5_reply(&mut stream, REP_NOT_ALLOWED).await;
                record_socks_event(
                    &engine,
                    &ctx,
                    &req.host,
                    req.port,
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

    let (eval, policy_id, policy_rev, default_proxy) = {
        let pol = ctx.policy.read().await;
        let eval = pol.evaluate(&EgressEvalInput {
            host: &req.host,
            port: req.port,
            protocol: ServiceProtocol::Socks5,
            method: EvalMethod::NotApplicable,
            raw_path: None,
            resolved_ips: &resolved_ips,
            ssh_user: None,
            ssh_key_purpose: None,
        });
        (
            eval,
            pol.policy().id.clone(),
            pol.policy().revision,
            pol.policy().upstream_proxy.clone(),
        )
    };

    let (rule_id, rule_label, upstream_proxy, decision_kind) = match eval {
        EgressEvalOutcome::Deny {
            rule_id,
            rule_label,
            reason,
            ..
        } => {
            let _ = write_socks5_reply(&mut stream, REP_NOT_ALLOWED).await;
            record_socks_event(
                &engine,
                &ctx,
                &req.host,
                req.port,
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
                        host: req.host.clone(),
                        port: req.port,
                        protocol: ServiceProtocol::Socks5,
                        resolved_addresses: resolved_ips.iter().map(ToString::to_string).collect(),
                        policy_id,
                        policy_revision: policy_rev,
                        policy_label: ctx.policy_label.clone(),
                        method: None,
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
                    install_session_allow_rule(&ctx, &req.host, req.port, ServiceProtocol::Socks5)
                        .await;
                }
                _ => {
                    let _ = write_socks5_reply(&mut stream, REP_NOT_ALLOWED).await;
                    record_socks_event(
                        &engine,
                        &ctx,
                        &req.host,
                        req.port,
                        EgressTrafficDecision::Denied,
                        rule_id,
                        rule_label,
                        0,
                        0,
                        started,
                        Some(format!("prompt denied: {reason}")),
                    )
                    .await;
                    return Ok(());
                }
            }
            (
                rule_id,
                rule_label,
                default_proxy,
                EgressTrafficDecision::Prompted,
            )
        }
        EgressEvalOutcome::Allow {
            rule_id,
            rule_label,
            upstream_proxy,
            ..
        } => (
            rule_id,
            rule_label,
            upstream_proxy,
            EgressTrafficDecision::Allowed,
        ),
        EgressEvalOutcome::InterceptAndInject {
            rule_id,
            rule_label,
            upstream_proxy,
            ..
        } => (
            Some(rule_id),
            (!rule_label.is_empty()).then_some(rule_label),
            upstream_proxy,
            EgressTrafficDecision::Allowed,
        ),
    };

    let mut upstream = match dial_upstream(&UpstreamDialSpec {
        session_id: ctx.session_id,
        target_host: &req.host,
        target_port: req.port,
        pinned_addrs: &pinned_addrs,
        use_tls: false,
        alpn_protocols: Vec::new(),
        session_ca_pems: &ctx.upstream_ca_pems,
        rule_ca_pem: None,
        upstream_proxy: upstream_proxy.as_ref(),
        secrets: engine.secrets().as_ref(),
    })
    .await
    {
        Ok(s) => s,
        Err(err) => {
            let _ = write_socks5_reply(&mut stream, REP_HOST_UNREACHABLE).await;
            record_socks_event(
                &engine,
                &ctx,
                &req.host,
                req.port,
                EgressTrafficDecision::Denied,
                rule_id,
                rule_label,
                0,
                0,
                started,
                Some(err.to_string()),
            )
            .await;
            return Ok(());
        }
    };

    write_socks5_reply(&mut stream, REP_SUCCEEDED).await?;
    let (sent, recvd) = tokio::io::copy_bidirectional(&mut stream, &mut upstream)
        .await
        .unwrap_or((0, 0));
    record_socks_event(
        &engine,
        &ctx,
        &req.host,
        req.port,
        decision_kind,
        rule_id,
        rule_label,
        sent,
        recvd,
        started,
        None,
    )
    .await;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn record_socks_event(
    engine: &EgressEngine,
    ctx: &EgressSessionContext,
    host: &str,
    port: u16,
    decision: EgressTrafficDecision,
    matched_rule_id: Option<String>,
    matched_rule_label: Option<String>,
    bytes_sent: u64,
    bytes_received: u64,
    started: Instant,
    reason: Option<String>,
) {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(1, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
    engine
        .sink()
        .record(EgressTrafficEvent {
            event_id: Uuid::now_v7().to_string(),
            session_id: ctx.session_id,
            timestamp_unix_ms: ts.max(1),
            host: sanitize_telemetry_host(host),
            port: port.max(1),
            protocol: ServiceProtocol::Socks5,
            method: None,
            path: None,
            decision,
            matched_rule_id,
            matched_rule_label,
            credential_slot: None,
            status_code: None,
            bytes_sent,
            bytes_received,
            latency_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            reason: sanitize_telemetry_reason(reason),
            ssh_user: None,
            ssh_key_fingerprint: None,
            placement: ctx.placement,
        })
        .await;
}
