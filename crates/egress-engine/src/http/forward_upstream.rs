//! Upstream HTTP/1.1 & WebSocket forwarding and interactive prompt resolution.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use gatehouse_wire::{
    EgressTrafficDecision, NetworkPromptOutcome, ServiceProtocol, UpstreamProxyConfig,
};
use http::{HeaderMap, HeaderValue, Request, Response, StatusCode, Uri};
use http_body_util::{BodyExt, combinators::BoxBody};
use hyper_util::rt::TokioIo;
use zeroize::Zeroizing;

use super::authority::{
    build_http_event, install_session_allow_rule, record_http_event, simple_response,
};
use super::forward::ForwardTarget;
use super::forward_body::{
    PreparedBody, ResponseTelemetryMeta, finalize_response, prepare_buffered_body,
};
use super::upstream_proxy::{UpstreamDialSpec, dial_upstream, format_authority};
use super::websocket::{WebSocketSecurity, handle_websocket_upgrade};
use crate::inject::{AppliedInjections, PlaceholderScanBody, ResponseScrubber};
use crate::{EgressEngine, EgressError, EgressSessionContext, PromptDecisionRequest};

const HEADER_RESPONSE_TIMEOUT: Duration = Duration::from_secs(120);

pub(super) struct UpstreamDispatchContext {
    pub engine: Arc<EgressEngine>,
    pub ctx: Arc<EgressSessionContext>,
    pub target: ForwardTarget,
    pub protocol: ServiceProtocol,
    pub method_str: String,
    pub canon_path: String,
    pub query: Option<String>,
    pub telemetry_path: String,
    pub matched_rule_id: Option<String>,
    pub matched_rule_label: Option<String>,
    pub rule_ca_pem: Option<String>,
    pub upstream_proxy: Option<UpstreamProxyConfig>,
    pub prompted: bool,
    pub started: Instant,
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub(super) async fn dispatch_upstream_http(
    req: Request<hyper::body::Incoming>,
    mut upstream_headers: HeaderMap,
    applied: AppliedInjections,
    body_needles: Vec<(String, Zeroizing<Vec<u8>>)>,
    is_ws: bool,
    meta: UpstreamDispatchContext,
) -> Result<Response<BoxBody<Bytes, EgressError>>, EgressError> {
    let dial_spec = UpstreamDialSpec {
        session_id: meta.ctx.session_id,
        target_host: &meta.target.host,
        target_port: meta.target.port,
        pinned_addrs: &meta.target.pinned_addrs,
        use_tls: meta.target.is_tls,
        alpn_protocols: vec![b"http/1.1".to_vec()],
        session_ca_pems: &meta.ctx.upstream_ca_pems,
        rule_ca_pem: meta.rule_ca_pem.as_deref(),
        upstream_proxy: meta.upstream_proxy.as_ref(),
        secrets: meta.engine.secrets().as_ref(),
    };
    if is_ws {
        let scrubber = (applied.should_scrub_response && !applied.scrub_secrets.is_empty())
            .then(|| ResponseScrubber::from_secrets(&applied.scrub_secrets));
        if scrubber.is_some() || !body_needles.is_empty() {
            // Prevent permessage-deflate so WS frame inspection and scrubbing remain exact.
            upstream_headers.remove("sec-websocket-extensions");
        }
        let engine_cb = Arc::clone(&meta.engine);
        let ctx_cb = Arc::clone(&meta.ctx);
        let target_cb = meta.target.clone();
        let slot_cb = applied.injected_slots.first().cloned();
        let has_inj = !applied.injected_slots.is_empty();
        let canon = meta.canon_path.clone();
        let query = meta.query.clone();
        return handle_websocket_upgrade(
            req,
            dial_spec,
            &canon,
            query.as_deref(),
            upstream_headers,
            WebSocketSecurity {
                forbidden_placeholders: body_needles,
                scrubber,
            },
            move |status, sent, recvd, latency, scrubbed, leaked_slot| {
                let (decision, slot, reason) = if let Some(ls) = leaked_slot {
                    (
                        EgressTrafficDecision::PlaceholderLeakBlocked,
                        Some(ls),
                        Some("placeholder exfiltration blocked in WebSocket frame".into()),
                    )
                } else if scrubbed {
                    (EgressTrafficDecision::Scrubbed, slot_cb, None)
                } else if has_inj {
                    (EgressTrafficDecision::Injected, slot_cb, None)
                } else if meta.prompted {
                    (EgressTrafficDecision::Prompted, slot_cb, None)
                } else {
                    (EgressTrafficDecision::Allowed, slot_cb, None)
                };
                let ev = build_http_event(
                    &ctx_cb,
                    &target_cb,
                    meta.protocol,
                    Some(&meta.method_str),
                    Some(meta.telemetry_path),
                    decision,
                    meta.matched_rule_id,
                    meta.matched_rule_label,
                    slot,
                    Some(status),
                    sent,
                    recvd,
                    latency,
                    reason,
                );
                tokio::spawn(async move {
                    engine_cb.sink().record(ev).await;
                });
            },
        )
        .await;
    }

    let method = req.method().clone();
    let needs_body_buffer =
        !applied.requires_body_signing.is_empty() || !applied.body_placeholder_swaps.is_empty();
    let authority = format_authority(&meta.target.host, meta.target.port);
    let pq_upstream = match &meta.query {
        Some(q) if !q.is_empty() => format!("{}?{q}", meta.canon_path),
        _ => meta.canon_path.clone(),
    };
    let uri = pq_upstream.parse::<Uri>().map_err(|_| {
        EgressError::InvalidRequest("failed to build canonical upstream URI".into())
    })?;
    upstream_headers.insert(
        http::header::HOST,
        HeaderValue::from_str(&authority)
            .map_err(|_| EgressError::InvalidRequest("invalid upstream host header".into()))?,
    );

    let (upstream_body, bytes_sent) = if needs_body_buffer {
        match prepare_buffered_body(
            req.into_body(),
            body_needles,
            &method,
            &meta.target.host,
            &meta.canon_path,
            meta.query.as_deref(),
            &mut upstream_headers,
            &applied,
        )
        .await?
        {
            PreparedBody::Ready { body, bytes_sent } => (body, bytes_sent),
            PreparedBody::PayloadTooLarge => {
                return Ok(simple_response(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "signed request body exceeds 16 MiB limit",
                ));
            }
            PreparedBody::PlaceholderLeaked(msg) => {
                record_http_event(
                    &meta.engine,
                    &meta.ctx,
                    &meta.target,
                    meta.protocol,
                    Some(&meta.method_str),
                    Some(meta.telemetry_path),
                    EgressTrafficDecision::PlaceholderLeakBlocked,
                    meta.matched_rule_id,
                    meta.matched_rule_label,
                    None,
                    Some(403),
                    0,
                    0,
                    meta.started,
                    Some(msg),
                )
                .await;
                return Ok(simple_response(
                    StatusCode::FORBIDDEN,
                    "placeholder exfiltration blocked in request body",
                ));
            }
        }
    } else {
        let len = req
            .headers()
            .get(http::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        (
            PlaceholderScanBody::new(req.into_body(), body_needles).boxed(),
            len,
        )
    };

    let upstream_io = match dial_upstream(&dial_spec).await {
        Ok(io) => io,
        Err(err) => {
            record_http_event(
                &meta.engine,
                &meta.ctx,
                &meta.target,
                meta.protocol,
                Some(&meta.method_str),
                Some(meta.telemetry_path),
                EgressTrafficDecision::Denied,
                meta.matched_rule_id,
                meta.matched_rule_label,
                applied.injected_slots.first().cloned(),
                Some(502),
                bytes_sent,
                0,
                meta.started,
                Some(err.to_string()),
            )
            .await;
            return Ok(simple_response(
                StatusCode::BAD_GATEWAY,
                "upstream dial failed",
            ));
        }
    };

    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(upstream_io))
        .await
        .map_err(|err| EgressError::Upstream(format!("upstream HTTP handshake failed: {err}")))?;
    tokio::spawn(async move {
        let _ = conn.await;
    });

    let mut out_req = Request::builder().method(method).uri(uri);
    for (k, v) in &upstream_headers {
        out_req = out_req.header(k, v);
    }
    let out_req = out_req
        .body(upstream_body)
        .map_err(|err| EgressError::Upstream(err.to_string()))?;

    let upstream_resp =
        match tokio::time::timeout(HEADER_RESPONSE_TIMEOUT, sender.send_request(out_req)).await {
            Ok(Ok(resp)) => resp,
            Ok(Err(err)) => {
                let msg = err.to_string();
                let is_leak = msg.contains("placeholder exfiltration");
                record_http_event(
                    &meta.engine,
                    &meta.ctx,
                    &meta.target,
                    meta.protocol,
                    Some(&meta.method_str),
                    Some(meta.telemetry_path),
                    if is_leak {
                        EgressTrafficDecision::PlaceholderLeakBlocked
                    } else {
                        EgressTrafficDecision::Denied
                    },
                    meta.matched_rule_id,
                    meta.matched_rule_label,
                    applied.injected_slots.first().cloned(),
                    Some(if is_leak { 403 } else { 502 }),
                    bytes_sent,
                    0,
                    meta.started,
                    Some(msg),
                )
                .await;
                return Ok(simple_response(
                    if is_leak {
                        StatusCode::FORBIDDEN
                    } else {
                        StatusCode::BAD_GATEWAY
                    },
                    if is_leak {
                        "placeholder exfiltration blocked"
                    } else {
                        "upstream failed"
                    },
                ));
            }
            Err(_) => {
                return Ok(simple_response(
                    StatusCode::GATEWAY_TIMEOUT,
                    "upstream response headers timed out",
                ));
            }
        };

    Ok(finalize_response(
        upstream_resp,
        &applied,
        ResponseTelemetryMeta {
            engine: meta.engine,
            ctx: meta.ctx,
            target: meta.target,
            protocol: meta.protocol,
            method: meta.method_str,
            path: meta.telemetry_path,
            matched_rule_id: meta.matched_rule_id,
            matched_rule_label: meta.matched_rule_label,
            injected_slot: applied.injected_slots.first().cloned(),
            prompted: meta.prompted,
            bytes_sent,
            started: meta.started,
        },
    ))
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn resolve_prompt(
    engine: &EgressEngine,
    ctx: &EgressSessionContext,
    target: &ForwardTarget,
    protocol: ServiceProtocol,
    policy_id: &str,
    policy_revision: u64,
    method: Option<String>,
    path: Option<String>,
) -> bool {
    let Some(decider) = engine.prompts() else {
        return false;
    };
    let req = PromptDecisionRequest {
        session_id: ctx.session_id,
        host: target.host.clone(),
        port: target.port,
        protocol,
        resolved_addresses: target
            .resolved_ips
            .iter()
            .map(ToString::to_string)
            .collect(),
        policy_id: policy_id.to_owned(),
        policy_revision,
        policy_label: ctx.policy_label.clone(),
        method,
        path,
        git_host_alias: None,
    };
    match decider.decide(req).await {
        Ok(NetworkPromptOutcome::AllowOnce) => true,
        Ok(NetworkPromptOutcome::AllowSession) => {
            install_session_allow_rule(ctx, &target.host, target.port, protocol).await;
            true
        }
        _ => false,
    }
}
