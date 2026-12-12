//! Policy-enforced local SSH TCP tunnel relay for Tier 1 orchestrators.

use std::collections::BTreeSet;
use std::net::IpAddr;
use std::sync::Arc;

use gatehouse_wire::{
    EgressTrafficDecision, EgressTrafficEvent, NetworkPromptOutcome, ServiceProtocol,
};
use tokio::net::TcpStream;
use uuid::Uuid;

use crate::http::{
    UpstreamDialSpec, dial_upstream, install_session_allow_rule, sanitize_telemetry_host,
    sanitize_telemetry_reason,
};
use crate::policy::{EgressEvalInput, EgressEvalOutcome, EvalMethod};
use crate::resolver::{EgressResolver, resolve_and_pin};
use crate::{EgressEngine, EgressSessionContext, PromptDecisionRequest};

/// Evaluates policy (including SSRF, Deny, Prompt, and `upstream_proxy`) before relaying SSH TCP.
#[allow(clippy::too_many_lines)]
pub(crate) async fn serve_local_ssh_tcp(
    mut client: TcpStream,
    engine: Arc<EgressEngine>,
    ctx: Arc<EgressSessionContext>,
    resolver: Arc<dyn EgressResolver>,
    host_ips: Arc<BTreeSet<IpAddr>>,
    host: String,
    remote_port: u16,
) {
    let started = std::time::Instant::now();
    let pinned_result = {
        let pol = ctx.policy.read().await;
        resolve_and_pin(
            resolver.as_ref(),
            &pol,
            &host,
            remote_port,
            ServiceProtocol::GitSsh,
            &host_ips,
        )
        .await
    };
    let Ok((resolved_ips, pinned)) = pinned_result else {
        return;
    };
    let (eval, policy_id, policy_rev, default_proxy) = {
        let pol = ctx.policy.read().await;
        let eval = pol.evaluate(&EgressEvalInput {
            host: &host,
            port: remote_port,
            protocol: ServiceProtocol::GitSsh,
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
    let (rule_id, rule_label, proxy, decision) = match eval {
        EgressEvalOutcome::Deny {
            rule_id,
            rule_label,
            reason,
            ..
        } => {
            emit_ssh_tcp_event(
                &engine,
                &ctx,
                &host,
                remote_port,
                EgressTrafficDecision::Denied,
                rule_id,
                rule_label,
                0,
                0,
                started,
                Some(reason),
            )
            .await;
            return;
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
                        host: host.clone(),
                        port: remote_port,
                        protocol: ServiceProtocol::GitSsh,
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
                    install_session_allow_rule(&ctx, &host, remote_port, ServiceProtocol::GitSsh)
                        .await;
                }
                _ => {
                    emit_ssh_tcp_event(
                        &engine,
                        &ctx,
                        &host,
                        remote_port,
                        EgressTrafficDecision::Denied,
                        rule_id,
                        rule_label,
                        0,
                        0,
                        started,
                        Some(format!("SSH TCP prompt rejected: {reason}")),
                    )
                    .await;
                    return;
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

    let Ok(mut upstream) = dial_upstream(&UpstreamDialSpec {
        session_id: ctx.session_id,
        target_host: &host,
        target_port: remote_port,
        pinned_addrs: &pinned,
        use_tls: false,
        alpn_protocols: Vec::new(),
        session_ca_pems: &ctx.upstream_ca_pems,
        rule_ca_pem: None,
        upstream_proxy: proxy.as_ref(),
        secrets: engine.secrets().as_ref(),
    })
    .await
    else {
        return;
    };
    let (sent, recvd) = tokio::io::copy_bidirectional(&mut client, &mut upstream)
        .await
        .unwrap_or((0, 0));
    emit_ssh_tcp_event(
        &engine,
        &ctx,
        &host,
        remote_port,
        decision,
        rule_id,
        rule_label,
        sent,
        recvd,
        started,
        Some("SSH TCP tunnel".into()),
    )
    .await;
}

#[allow(clippy::too_many_arguments)]
async fn emit_ssh_tcp_event(
    engine: &EgressEngine,
    ctx: &EgressSessionContext,
    host: &str,
    port: u16,
    decision: EgressTrafficDecision,
    matched_rule_id: Option<String>,
    matched_rule_label: Option<String>,
    bytes_sent: u64,
    bytes_received: u64,
    started: std::time::Instant,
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
            protocol: ServiceProtocol::GitSsh,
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
