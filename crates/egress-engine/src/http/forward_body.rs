use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};
use std::time::Instant;

use bytes::Bytes;
use gatehouse_wire::{EgressTrafficDecision, ServiceProtocol};
use http::{HeaderMap, HeaderValue, Method, Response};
use http_body::{Body, Frame};
use http_body_util::{BodyExt, combinators::BoxBody};
use zeroize::Zeroizing;

use super::authority::{build_http_event, replace_bytes};
use super::forward::ForwardTarget;
use super::redact::strip_hop_by_hop_headers;
use crate::inject::{
    AppliedInjections, BodyCompletionCallback, MAX_SIGNED_BODY_BYTES, PlaceholderScanBody,
    ResponseScrubber, ScrubbedBody, SigningBudgetGuard, apply_body_signatures,
};
use crate::{EgressEngine, EgressError, EgressSessionContext};

pub(super) enum PreparedBody {
    Ready {
        body: BoxBody<Bytes, EgressError>,
        bytes_sent: u64,
    },
    PayloadTooLarge,
    PlaceholderLeaked(String),
}

/// Streams, scans, budgets, swaps, and signs an outbound request body without unbounded buffering.
#[allow(clippy::too_many_arguments)]
pub(super) async fn prepare_buffered_body(
    incoming: hyper::body::Incoming,
    body_needles: Vec<(String, Zeroizing<Vec<u8>>)>,
    method: &Method,
    target_host: &str,
    canon_path: &str,
    query: Option<&str>,
    upstream_headers: &mut HeaderMap,
    applied: &AppliedInjections,
) -> Result<PreparedBody, EgressError> {
    let mut scanned = PlaceholderScanBody::new(incoming, body_needles);
    let mut budget = SigningBudgetGuard::new();
    let mut raw = Zeroizing::new(Vec::new());

    while let Some(next) = scanned.frame().await {
        match next {
            Ok(frame) => {
                if let Some(data) = frame.data_ref() {
                    if raw.len().saturating_add(data.len()) > MAX_SIGNED_BODY_BYTES {
                        return Ok(PreparedBody::PayloadTooLarge);
                    }
                    if budget.reserve(data.len()).await.is_err() {
                        return Ok(PreparedBody::PayloadTooLarge);
                    }
                    raw.extend_from_slice(data);
                }
            }
            Err(err) => return Ok(PreparedBody::PlaceholderLeaked(err.to_string())),
        }
    }

    let mut swapped = raw;
    for (ph, secret) in &applied.body_placeholder_swaps {
        let next = replace_bytes(&swapped, ph.as_bytes(), secret.as_bytes());
        if next.len() > MAX_SIGNED_BODY_BYTES {
            return Ok(PreparedBody::PayloadTooLarge);
        }
        if next.len() > swapped.len() && budget.reserve(next.len() - swapped.len()).await.is_err() {
            return Ok(PreparedBody::PayloadTooLarge);
        }
        swapped = Zeroizing::new(next);
    }

    if !applied.requires_body_signing.is_empty() {
        apply_body_signatures(
            method,
            target_host,
            canon_path,
            query,
            upstream_headers,
            &swapped,
            &applied.requires_body_signing,
        )?;
    }

    upstream_headers.insert(
        http::header::CONTENT_LENGTH,
        HeaderValue::from_str(&swapped.len().to_string())
            .map_err(|_| EgressError::Upstream("invalid content-length".into()))?,
    );
    let len = swapped.len() as u64;
    let body = BudgetedBytesBody {
        data: Some(swapped),
        _budget: budget,
    };
    Ok(PreparedBody::Ready {
        body: body.boxed(),
        bytes_sent: len,
    })
}

/// Retains signing budget permits and zeroized payload bytes until the request body finishes.
struct BudgetedBytesBody {
    data: Option<Zeroizing<Vec<u8>>>,
    _budget: SigningBudgetGuard,
}

impl Body for BudgetedBytesBody {
    type Data = Bytes;
    type Error = EgressError;

    fn poll_frame(
        self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let this = self.get_mut();
        match this.data.take() {
            Some(buf) if !buf.is_empty() => {
                Poll::Ready(Some(Ok(Frame::data(Bytes::from(buf.as_slice().to_vec())))))
            }
            _ => Poll::Ready(None),
        }
    }

    fn is_end_stream(&self) -> bool {
        self.data.as_ref().is_none_or(|b| b.is_empty())
    }
}

/// Counts streamed response bytes and emits final telemetry on completion/drop.
struct MeteredBody<B> {
    inner: B,
    bytes_received: u64,
    on_complete: Option<BodyCompletionCallback>,
}

impl<B> Drop for MeteredBody<B> {
    fn drop(&mut self) {
        if let Some(cb) = self.on_complete.take() {
            cb(false, self.bytes_received);
        }
    }
}

impl<B> Body for MeteredBody<B>
where
    B: Body<Data = Bytes> + Unpin,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    type Data = Bytes;
    type Error = EgressError;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let this = self.get_mut();
        match Pin::new(&mut this.inner).poll_frame(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(None) => {
                if let Some(cb) = this.on_complete.take() {
                    cb(false, this.bytes_received);
                }
                Poll::Ready(None)
            }
            Poll::Ready(Some(Err(err))) => {
                if let Some(cb) = this.on_complete.take() {
                    cb(false, this.bytes_received);
                }
                Poll::Ready(Some(Err(EgressError::Upstream(err.into().to_string()))))
            }
            Poll::Ready(Some(Ok(frame))) => {
                if let Some(data) = frame.data_ref() {
                    this.bytes_received = this.bytes_received.saturating_add(data.len() as u64);
                }
                Poll::Ready(Some(Ok(frame)))
            }
        }
    }
}

pub(super) struct ResponseTelemetryMeta {
    pub(super) engine: Arc<EgressEngine>,
    pub(super) ctx: Arc<EgressSessionContext>,
    pub(super) target: ForwardTarget,
    pub(super) protocol: ServiceProtocol,
    pub(super) method: String,
    pub(super) path: String,
    pub(super) matched_rule_id: Option<String>,
    pub(super) matched_rule_label: Option<String>,
    pub(super) injected_slot: Option<String>,
    pub(super) prompted: bool,
    pub(super) bytes_sent: u64,
    pub(super) started: Instant,
}

/// Wraps the upstream response in scrubbing/metering and defers telemetry until stream completion.
pub(super) fn finalize_response(
    upstream_resp: Response<hyper::body::Incoming>,
    applied: &AppliedInjections,
    meta: ResponseTelemetryMeta,
) -> Response<BoxBody<Bytes, EgressError>> {
    let status = upstream_resp.status();
    let (mut parts, body) = upstream_resp.into_parts();
    strip_hop_by_hop_headers(&mut parts.headers, false);
    let header_len = parts
        .headers
        .get(http::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);

    let has_injections = !applied.injected_slots.is_empty();
    let cb: BodyCompletionCallback = Box::new(move |was_scrubbed, streamed_bytes| {
        let decision = if was_scrubbed {
            EgressTrafficDecision::Scrubbed
        } else if has_injections {
            EgressTrafficDecision::Injected
        } else if meta.prompted {
            EgressTrafficDecision::Prompted
        } else {
            EgressTrafficDecision::Allowed
        };
        let latency = u64::try_from(meta.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let ev = build_http_event(
            &meta.ctx,
            &meta.target,
            meta.protocol,
            Some(&meta.method),
            Some(meta.path),
            decision,
            meta.matched_rule_id,
            meta.matched_rule_label,
            meta.injected_slot,
            Some(status.as_u16()),
            meta.bytes_sent,
            streamed_bytes.max(header_len),
            latency,
            None,
        );
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let engine = Arc::clone(&meta.engine);
            handle.spawn(async move {
                engine.sink().record(ev).await;
            });
        }
    });

    let final_body: BoxBody<Bytes, EgressError> =
        if applied.should_scrub_response && !applied.scrub_secrets.is_empty() {
            let scrubbed_flag = Arc::new(AtomicBool::new(false));
            let scrubber = ResponseScrubber::from_secrets(&applied.scrub_secrets);
            if scrubber.scrub_headers(&mut parts.headers) {
                scrubbed_flag.store(true, Ordering::Release);
            }
            ScrubbedBody::with_completion(body, scrubber, scrubbed_flag, Some(cb)).boxed()
        } else {
            MeteredBody {
                inner: body,
                bytes_received: 0,
                on_complete: Some(cb),
            }
            .boxed()
        };

    Response::from_parts(parts, final_body)
}
