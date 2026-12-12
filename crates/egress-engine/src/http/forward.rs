use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Instant;

use bytes::Bytes;
use gatehouse_wire::{EgressTrafficDecision, HttpMethod, ServiceProtocol};
use http::{HeaderValue, Request, Response, StatusCode};
use http_body_util::combinators::BoxBody;

use super::authority::{ensure_authority_consistent, record_http_event, simple_response};
use super::forward_upstream::{UpstreamDispatchContext, dispatch_upstream_http, resolve_prompt};
use super::redact::{sanitize_path_for_telemetry, strip_hop_by_hop_headers};
use super::websocket::is_websocket_upgrade_request;
use crate::inject::{
    ActivePlaceholders, AppliedInjections, apply_request_injections,
    ensure_cleartext_injection_allowed,
};
use crate::policy::{EgressEvalInput, EgressEvalOutcome, EvalMethod, canonical_path};
use crate::{EgressEngine, EgressError, EgressSessionContext};

/// Context for an intercepted HTTPS or plain HTTP forwarding target.
#[derive(Clone)]
pub struct ForwardTarget {
    pub host: String,
    pub port: u16,
    pub is_tls: bool,
    pub resolved_ips: Vec<IpAddr>,
    pub pinned_addrs: Vec<SocketAddr>,
}

/// Evaluates, injects, forwards, scrubs, and records one HTTP/HTTPS/WS request.
#[allow(clippy::too_many_lines)]
pub async fn forward_http_request(
    engine: Arc<EgressEngine>,
    ctx: Arc<EgressSessionContext>,
    target: ForwardTarget,
    req: Request<hyper::body::Incoming>,
) -> Result<Response<BoxBody<Bytes, EgressError>>, EgressError> {
    let started = Instant::now();
    let method_str = req.method().as_str().to_owned();
    let is_ws = is_websocket_upgrade_request(req.method(), req.headers());
    let protocol = match (target.is_tls, is_ws) {
        (true, true) => ServiceProtocol::Wss,
        (true, false) => ServiceProtocol::Https,
        (false, true) => ServiceProtocol::Ws,
        (false, false) => ServiceProtocol::Http,
    };

    if let Err(status) = ensure_authority_consistent(&req, &target) {
        return Ok(simple_response(status, "authority mismatch"));
    }

    let raw_pq = req
        .uri()
        .path_and_query()
        .map_or("/", http::uri::PathAndQuery::as_str)
        .to_owned();
    let mut query = req.uri().query().map(ToOwned::to_owned);
    let canon_path = match canonical_path(req.uri().path()) {
        Ok(p) => p,
        Err(err) => {
            record_http_event(
                &engine,
                &ctx,
                &target,
                protocol,
                Some(&method_str),
                None,
                EgressTrafficDecision::Denied,
                None,
                None,
                None,
                Some(400),
                0,
                0,
                started,
                Some(err.to_string()),
            )
            .await;
            return Ok(simple_response(StatusCode::BAD_REQUEST, "invalid path"));
        }
    };
    let telemetry_path = sanitize_path_for_telemetry(&canon_path, query.as_deref());
    let eval_method = match method_str.parse::<HttpMethod>() {
        Ok(m) => EvalMethod::Known(m),
        Err(_) => EvalMethod::Unknown,
    };

    let (outcome, policy_id, policy_rev, ws_allowed) = {
        let guard = ctx.policy.read().await;
        let eval = guard.evaluate(&EgressEvalInput {
            host: &target.host,
            port: target.port,
            protocol,
            method: eval_method,
            raw_path: Some(&canon_path),
            resolved_ips: &target.resolved_ips,
            ssh_user: None,
            ssh_key_purpose: None,
        });
        (
            eval,
            guard.policy().id.clone(),
            guard.policy().revision,
            guard.policy().websocket_enabled,
        )
    };

    let (
        matched_rule_id,
        matched_rule_label,
        matched_rule_proto,
        injections,
        rule_ca_pem,
        upstream_proxy,
        prompted,
    ) = match outcome {
        EgressEvalOutcome::Deny {
            rule_id,
            rule_label,
            reason,
            ..
        } => {
            let status = if eval_method == EvalMethod::Unknown && rule_id.is_none() {
                StatusCode::METHOD_NOT_ALLOWED
            } else {
                StatusCode::FORBIDDEN
            };
            record_http_event(
                &engine,
                &ctx,
                &target,
                protocol,
                Some(&method_str),
                Some(telemetry_path),
                EgressTrafficDecision::Denied,
                rule_id,
                rule_label,
                None,
                Some(status.as_u16()),
                0,
                0,
                started,
                Some(reason),
            )
            .await;
            return Ok(simple_response(status, "blocked by egress policy"));
        }
        EgressEvalOutcome::Prompt {
            rule_id,
            rule_label,
            reason,
            ..
        } => {
            // Pass canonical path without query string so secrets never enter durable prompts.
            let prompt_ok = resolve_prompt(
                &engine,
                &ctx,
                &target,
                protocol,
                &policy_id,
                policy_rev,
                Some(method_str.clone()),
                Some(canon_path.clone()),
            )
            .await;
            if !prompt_ok {
                record_http_event(
                    &engine,
                    &ctx,
                    &target,
                    protocol,
                    Some(&method_str),
                    Some(telemetry_path),
                    EgressTrafficDecision::Denied,
                    rule_id,
                    rule_label,
                    None,
                    Some(403),
                    0,
                    0,
                    started,
                    Some(format!("interactive prompt rejected: {reason}")),
                )
                .await;
                return Ok(simple_response(StatusCode::FORBIDDEN, "prompt denied"));
            }
            let proxy = ctx.policy.read().await.policy().upstream_proxy.clone();
            (rule_id, rule_label, None, Vec::new(), None, proxy, true)
        }
        EgressEvalOutcome::Allow {
            rule_id,
            rule_label,
            rule_protocol,
            upstream_ca_pem,
            upstream_proxy,
            ..
        } => (
            rule_id,
            rule_label,
            rule_protocol,
            Vec::new(),
            upstream_ca_pem,
            upstream_proxy,
            false,
        ),
        EgressEvalOutcome::InterceptAndInject {
            rule_id,
            rule_label,
            rule_protocol,
            injections,
            upstream_ca_pem,
            upstream_proxy,
            ..
        } => {
            if let Err(err) = ensure_cleartext_injection_allowed(protocol, rule_protocol) {
                return Ok(simple_response(StatusCode::FORBIDDEN, &err.to_string()));
            }
            let label = (!rule_label.is_empty()).then_some(rule_label);
            (
                Some(rule_id),
                label,
                Some(rule_protocol),
                injections,
                upstream_ca_pem,
                upstream_proxy,
                false,
            )
        }
    };

    if is_ws
        && !ws_allowed
        && !matches!(
            matched_rule_proto,
            Some(ServiceProtocol::Ws | ServiceProtocol::Wss)
        )
    {
        return Ok(simple_response(
            StatusCode::FORBIDDEN,
            "WebSocket upgrades are disabled by policy",
        ));
    }

    let placeholders = ActivePlaceholders::from_bindings(&ctx.bindings);
    let allowed_locs = placeholders.disallowed_for((!injections.is_empty()).then_some(&injections));
    if let Err(leaked_slot) =
        placeholders.ensure_no_head_leak(req.headers(), &raw_pq, &allowed_locs)
    {
        record_http_event(
            &engine,
            &ctx,
            &target,
            protocol,
            Some(&method_str),
            Some(telemetry_path),
            EgressTrafficDecision::PlaceholderLeakBlocked,
            matched_rule_id,
            matched_rule_label,
            Some(leaked_slot),
            Some(403),
            0,
            0,
            started,
            Some("outbound placeholder exfiltration blocked".into()),
        )
        .await;
        return Ok(simple_response(
            StatusCode::FORBIDDEN,
            "placeholder exfiltration blocked",
        ));
    }

    let mut upstream_headers = req.headers().clone();
    strip_hop_by_hop_headers(&mut upstream_headers, is_ws);
    let applied = if injections.is_empty() {
        AppliedInjections::default()
    } else {
        match apply_request_injections(
            ctx.session_id,
            engine.secrets().as_ref(),
            &injections,
            &placeholders,
            &mut upstream_headers,
            &mut query,
        )
        .await
        {
            Ok(a) => a,
            Err(err) => {
                record_http_event(
                    &engine,
                    &ctx,
                    &target,
                    protocol,
                    Some(&method_str),
                    Some(telemetry_path),
                    EgressTrafficDecision::Denied,
                    matched_rule_id,
                    matched_rule_label,
                    injections.first().map(|i| i.credential_slot.clone()),
                    Some(502),
                    0,
                    0,
                    started,
                    Some(err.to_string()),
                )
                .await;
                return Ok(simple_response(
                    StatusCode::BAD_GATEWAY,
                    "credential resolution failed",
                ));
            }
        }
    };

    if applied.should_scrub_response {
        upstream_headers.insert(
            http::header::ACCEPT_ENCODING,
            HeaderValue::from_static("identity"),
        );
    }

    let body_needles = placeholders.forbidden_body_needles(&allowed_locs);
    dispatch_upstream_http(
        req,
        upstream_headers,
        applied,
        body_needles,
        is_ws,
        UpstreamDispatchContext {
            engine,
            ctx,
            target,
            protocol,
            method_str,
            canon_path,
            query,
            telemetry_path,
            matched_rule_id,
            matched_rule_label,
            rule_ca_pem,
            upstream_proxy,
            prompted,
            started,
        },
    )
    .await
}
