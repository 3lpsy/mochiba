use std::fmt::Write as _;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use bytes::Bytes;
use http::{HeaderMap, HeaderValue};
use http_body::{Body, Frame};
use zeroize::Zeroizing;

use super::sigv4::extract_aws_sub_secrets;
use crate::{EgressError, ResolvedSecret};

pub const REDACTED_MARKER: &[u8] = b"[REDACTED_EGRESS_SECRET]";

/// Pure-Rust constant-memory multi-pattern streaming response scrubber.
#[derive(Clone)]
pub struct ResponseScrubber {
    patterns: Vec<Zeroizing<Vec<u8>>>,
    max_overlap: usize,
}

impl ResponseScrubber {
    pub fn from_secrets(secrets: &[ResolvedSecret]) -> Self {
        let mut patterns: Vec<Zeroizing<Vec<u8>>> = Vec::new();
        for secret in secrets {
            register_secret_variants(&mut patterns, secret.as_bytes());
            if let Ok(text) = secret.as_str() {
                for sub in extract_aws_sub_secrets(text) {
                    register_secret_variants(&mut patterns, sub.as_bytes());
                }
            }
        }
        // Longest patterns first so full secrets match before shorter prefixes.
        patterns.sort_by_key(|p| std::cmp::Reverse(p.len()));
        let max_overlap = patterns
            .iter()
            .map(|p| p.len())
            .max()
            .unwrap_or(0)
            .saturating_sub(1);
        Self {
            patterns,
            max_overlap,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.patterns.is_empty()
    }

    /// Scrubs secret variants from response headers and strips `Content-Length` if active.
    pub fn scrub_headers(&self, headers: &mut HeaderMap) -> bool {
        if self.patterns.is_empty() {
            return false;
        }
        headers.remove(http::header::CONTENT_LENGTH);
        self.scrub_header_map(headers)
    }

    /// Scrubs secret variants from a trailer or upgrade `HeaderMap` without touching Content-Length.
    pub fn scrub_header_map(&self, headers: &mut HeaderMap) -> bool {
        if self.patterns.is_empty() {
            return false;
        }
        let mut scrubbed = false;
        let keys: Vec<_> = headers.keys().cloned().collect();
        for key in keys {
            let values: Vec<_> = headers.get_all(&key).iter().cloned().collect();
            let mut changed = false;
            let mut new_vals = Vec::with_capacity(values.len());
            for val in values {
                let (replaced, hit) = self.scrub_slice_complete(val.as_bytes());
                if hit {
                    changed = true;
                    scrubbed = true;
                    if let Ok(hv) = HeaderValue::from_bytes(&replaced) {
                        new_vals.push(hv);
                    }
                } else {
                    new_vals.push(val);
                }
            }
            if changed {
                headers.remove(&key);
                for nv in new_vals {
                    headers.append(&key, nv);
                }
            }
        }
        scrubbed
    }

    /// Scrubs a complete byte buffer in one pass.
    pub fn scrub_slice_complete(&self, input: &[u8]) -> (Vec<u8>, bool) {
        if self.patterns.is_empty() || input.is_empty() {
            return (input.to_vec(), false);
        }
        let mut out = Vec::with_capacity(input.len());
        let mut i = 0;
        let mut hit = false;
        while i < input.len() {
            if let Some(len) = self.match_at(input, i) {
                out.extend_from_slice(REDACTED_MARKER);
                i += len;
                hit = true;
            } else {
                out.push(input[i]);
                i += 1;
            }
        }
        (out, hit)
    }

    fn match_at(&self, data: &[u8], pos: usize) -> Option<usize> {
        let rest = &data[pos..];
        for pat in &self.patterns {
            if rest.starts_with(pat) {
                return Some(pat.len());
            }
        }
        None
    }
}

/// Callback invoked once when a streamed response body completes or is dropped.
pub type BodyCompletionCallback = Box<dyn FnOnce(bool, u64) + Send + Sync>;

/// Streaming `http_body::Body` that scrubs secrets across chunk boundaries and trailers.
pub struct ScrubbedBody<B> {
    inner: B,
    scrubber: ResponseScrubber,
    pending: Vec<u8>,
    pending_trailers: Option<HeaderMap>,
    eof: bool,
    scrubbed_flag: Arc<AtomicBool>,
    bytes_received: u64,
    on_complete: Option<BodyCompletionCallback>,
}

impl<B> ScrubbedBody<B> {
    pub fn new(inner: B, scrubber: ResponseScrubber, scrubbed_flag: Arc<AtomicBool>) -> Self {
        Self::with_completion(inner, scrubber, scrubbed_flag, None)
    }

    pub fn with_completion(
        inner: B,
        scrubber: ResponseScrubber,
        scrubbed_flag: Arc<AtomicBool>,
        on_complete: Option<BodyCompletionCallback>,
    ) -> Self {
        Self {
            inner,
            scrubber,
            pending: Vec::new(),
            pending_trailers: None,
            eof: false,
            scrubbed_flag,
            bytes_received: 0,
            on_complete,
        }
    }

    fn fire_completion(&mut self) {
        if let Some(cb) = self.on_complete.take() {
            cb(
                self.scrubbed_flag.load(Ordering::Acquire),
                self.bytes_received,
            );
        }
    }

    fn drain_ready(&mut self, flush_all: bool) -> Option<Bytes> {
        if self.pending.is_empty() {
            return None;
        }
        let mut out = Vec::new();
        let mut i = 0;
        let limit = if flush_all {
            self.pending.len()
        } else {
            self.pending.len().saturating_sub(self.scrubber.max_overlap)
        };
        // Only match while i < limit so full max_overlap+1 bytes are present before deciding.
        while i < limit {
            if let Some(len) = self.scrubber.match_at(&self.pending, i) {
                out.extend_from_slice(REDACTED_MARKER);
                self.scrubbed_flag.store(true, Ordering::Release);
                i += len;
            } else {
                out.push(self.pending[i]);
                i += 1;
            }
        }
        self.pending.drain(..i);
        (!out.is_empty()).then(|| Bytes::from(out))
    }
}

impl<B> Drop for ScrubbedBody<B> {
    fn drop(&mut self) {
        self.fire_completion();
    }
}

impl<B> Body for ScrubbedBody<B>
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
        loop {
            if let Some(trailers) = this.pending_trailers.take() {
                if let Some(bytes) = this.drain_ready(true) {
                    this.pending_trailers = Some(trailers);
                    return Poll::Ready(Some(Ok(Frame::data(bytes))));
                }
                return Poll::Ready(Some(Ok(Frame::trailers(trailers))));
            }
            if this.eof {
                if let Some(bytes) = this.drain_ready(true) {
                    return Poll::Ready(Some(Ok(Frame::data(bytes))));
                }
                this.fire_completion();
                return Poll::Ready(None);
            }
            match Pin::new(&mut this.inner).poll_frame(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(None) => {
                    this.eof = true;
                    if let Some(bytes) = this.drain_ready(true) {
                        return Poll::Ready(Some(Ok(Frame::data(bytes))));
                    }
                    this.fire_completion();
                    return Poll::Ready(None);
                }
                Poll::Ready(Some(Err(err))) => {
                    this.fire_completion();
                    return Poll::Ready(Some(Err(EgressError::Upstream(err.into().to_string()))));
                }
                Poll::Ready(Some(Ok(frame))) => {
                    if let Some(data) = frame.data_ref() {
                        this.bytes_received = this.bytes_received.saturating_add(data.len() as u64);
                        this.pending.extend_from_slice(data);
                        if let Some(bytes) = this.drain_ready(false) {
                            return Poll::Ready(Some(Ok(Frame::data(bytes))));
                        }
                    } else if let Ok(mut trailers) = frame.into_trailers() {
                        if this.scrubber.scrub_header_map(&mut trailers) {
                            this.scrubbed_flag.store(true, Ordering::Release);
                        }
                        if let Some(bytes) = this.drain_ready(true) {
                            this.pending_trailers = Some(trailers);
                            return Poll::Ready(Some(Ok(Frame::data(bytes))));
                        }
                        return Poll::Ready(Some(Ok(Frame::trailers(trailers))));
                    }
                }
            }
        }
    }
}

fn register_secret_variants(patterns: &mut Vec<Zeroizing<Vec<u8>>>, raw: &[u8]) {
    if raw.len() < 4 {
        return;
    }
    push_unique(patterns, raw.to_vec());
    push_unique(patterns, STANDARD.encode(raw).into_bytes());
    push_unique(patterns, URL_SAFE_NO_PAD.encode(raw).into_bytes());
    if let Ok(text) = std::str::from_utf8(raw) {
        let pct = percent_encode_secret(text);
        if pct.as_bytes() != raw {
            push_unique(patterns, pct.into_bytes());
        }
    }
}

fn push_unique(list: &mut Vec<Zeroizing<Vec<u8>>>, item: Vec<u8>) {
    if !item.is_empty()
        && !list
            .iter()
            .any(|existing| existing.as_slice() == item.as_slice())
    {
        list.push(Zeroizing::new(item));
    }
}

fn percent_encode_secret(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}
