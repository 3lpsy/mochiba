use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};

use bytes::Bytes;
use futures_util::Stream;
use gatehouse_wire::ensure_external_mcp_url_safe;
use url::Url;

use crate::McpError;

/// Bounds raw SSE byte buffering before `eventsource_stream` sees chunks so unterminated streams cannot OOM.
pub(crate) struct BoundedSseBytes<S> {
    inner: Pin<Box<S>>,
    max_event_bytes: usize,
    since_boundary: usize,
    prev_was_newline: bool,
    max_phase_bytes: Option<usize>,
    phase_bytes: usize,
    phase_done: Option<Arc<AtomicBool>>,
    failed: bool,
}

impl<S> BoundedSseBytes<S> {
    /// Caps both per-event bytes (since last blank-line boundary) and cumulative response bytes.
    pub(crate) fn bounded_response(stream: S, max_bytes: usize) -> Self {
        Self {
            inner: Box::pin(stream),
            max_event_bytes: max_bytes,
            since_boundary: 0,
            prev_was_newline: false,
            max_phase_bytes: Some(max_bytes),
            phase_bytes: 0,
            phase_done: None,
            failed: false,
        }
    }

    /// Caps per-event bytes indefinitely and caps cumulative bytes until `handshake_done` becomes true.
    pub(crate) fn long_lived_sse(
        stream: S,
        max_event_bytes: usize,
        handshake_done: Arc<AtomicBool>,
    ) -> Self {
        Self {
            inner: Box::pin(stream),
            max_event_bytes,
            since_boundary: 0,
            prev_was_newline: false,
            max_phase_bytes: Some(max_event_bytes),
            phase_bytes: 0,
            phase_done: Some(handshake_done),
            failed: false,
        }
    }

    fn inspect_chunk(&mut self, chunk: &[u8]) -> Result<(), McpError> {
        let enforce_phase = self
            .phase_done
            .as_ref()
            .is_none_or(|done| !done.load(Ordering::Acquire));
        if enforce_phase && let Some(limit) = self.max_phase_bytes {
            self.phase_bytes = self.phase_bytes.saturating_add(chunk.len());
            if self.phase_bytes > limit {
                return Err(McpError::FrameTooLarge);
            }
        }
        for &byte in chunk {
            self.since_boundary = self.since_boundary.saturating_add(1);
            if self.since_boundary > self.max_event_bytes {
                return Err(McpError::FrameTooLarge);
            }
            if byte == b'\n' {
                if self.prev_was_newline {
                    self.since_boundary = 0;
                    self.prev_was_newline = false;
                } else {
                    self.prev_was_newline = true;
                }
            } else if byte != b'\r' {
                self.prev_was_newline = false;
            }
        }
        Ok(())
    }
}

impl<S, E> Stream for BoundedSseBytes<S>
where
    S: Stream<Item = Result<Bytes, E>>,
    E: std::fmt::Display,
{
    type Item = Result<Bytes, McpError>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.failed {
            return Poll::Ready(None);
        }
        match self.inner.as_mut().poll_next(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Ready(Some(Err(err))) => {
                self.failed = true;
                Poll::Ready(Some(Err(McpError::Upstream(format!(
                    "SSE stream read error: {err}"
                )))))
            }
            Poll::Ready(Some(Ok(chunk))) => {
                if let Err(err) = self.inspect_chunk(&chunk) {
                    self.failed = true;
                    return Poll::Ready(Some(Err(err)));
                }
                Poll::Ready(Some(Ok(chunk)))
            }
        }
    }
}

/// Validates a legacy MCP SSE `event: endpoint` URL as exact same-origin (and HTTPS SSRF-safe).
pub fn ensure_same_origin_endpoint(
    base: &Url,
    advertised: &str,
    require_https_ssrf: bool,
) -> Result<Url, McpError> {
    if advertised.is_empty()
        || advertised.len() > gatehouse_wire::MAX_MCP_URL_BYTES
        || advertised.chars().any(char::is_control)
    {
        return Err(McpError::Invalid(
            "invalid SSE advertised endpoint URL".into(),
        ));
    }
    let resolved = base
        .join(advertised)
        .map_err(|_| McpError::Invalid("unparseable SSE advertised endpoint URL".into()))?;
    if !resolved.username().is_empty()
        || resolved.password().is_some()
        || resolved.fragment().is_some()
    {
        return Err(McpError::Invalid(
            "SSE endpoint must not include credentials or fragment".into(),
        ));
    }
    if resolved.scheme() != base.scheme()
        || resolved.host_str() != base.host_str()
        || resolved.port_or_known_default() != base.port_or_known_default()
    {
        return Err(McpError::Invalid(
            "SSE endpoint must match the exact origin of the configured SSE URL".into(),
        ));
    }
    if require_https_ssrf {
        ensure_external_mcp_url_safe(resolved.as_str())
            .map_err(|err| McpError::Invalid(format!("unsafe SSE endpoint URL: {err}")))?;
    }
    Ok(resolved)
}
