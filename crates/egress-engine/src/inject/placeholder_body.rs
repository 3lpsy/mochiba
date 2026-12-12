use std::pin::Pin;
use std::task::{Context, Poll};

use bytes::Bytes;
use http::HeaderMap;
use http_body::{Body, Frame};
use zeroize::Zeroizing;

use super::placeholder::contains_subslice;
use crate::EgressError;

/// Streaming body wrapper scanning data chunks and HTTP trailers with a sliding overlap window.
pub struct PlaceholderScanBody<B> {
    inner: B,
    needles: Vec<(String, Zeroizing<Vec<u8>>)>,
    max_overlap: usize,
    tail: Vec<u8>,
    leaked_slot: Option<String>,
}

impl<B> PlaceholderScanBody<B> {
    pub fn new(inner: B, needles: Vec<(String, Zeroizing<Vec<u8>>)>) -> Self {
        let max_len = needles.iter().map(|(_, n)| n.len()).max().unwrap_or(0);
        let max_overlap = max_len.saturating_sub(1);
        Self {
            inner,
            needles,
            max_overlap,
            tail: Vec::with_capacity(max_overlap),
            leaked_slot: None,
        }
    }

    pub fn leaked_slot(&self) -> Option<&str> {
        self.leaked_slot.as_deref()
    }

    fn scan_chunk(&mut self, chunk: &[u8]) -> Result<(), String> {
        if self.needles.is_empty() || chunk.is_empty() {
            return Ok(());
        }
        let mut window = Vec::with_capacity(self.tail.len() + chunk.len());
        window.extend_from_slice(&self.tail);
        window.extend_from_slice(chunk);
        for (slot, needle) in &self.needles {
            if !needle.is_empty() && contains_subslice(&window, needle) {
                self.leaked_slot = Some(slot.clone());
                return Err(slot.clone());
            }
        }
        self.tail.clear();
        if self.max_overlap > 0 {
            let keep = self.max_overlap.min(window.len());
            self.tail.extend_from_slice(&window[window.len() - keep..]);
        }
        Ok(())
    }

    fn scan_trailers(&mut self, trailers: &HeaderMap) -> Result<(), String> {
        if self.needles.is_empty() {
            return Ok(());
        }
        for (name, val) in trailers {
            for (slot, needle) in &self.needles {
                if !needle.is_empty()
                    && (contains_subslice(name.as_str().as_bytes(), needle)
                        || contains_subslice(val.as_bytes(), needle))
                {
                    self.leaked_slot = Some(slot.clone());
                    return Err(slot.clone());
                }
            }
        }
        Ok(())
    }
}

impl<B> Body for PlaceholderScanBody<B>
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
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Ready(Some(Err(err))) => {
                Poll::Ready(Some(Err(EgressError::Upstream(err.into().to_string()))))
            }
            Poll::Ready(Some(Ok(frame))) => {
                if let Some(data) = frame.data_ref()
                    && let Err(slot) = this.scan_chunk(data)
                {
                    return Poll::Ready(Some(Err(EgressError::Denied(format!(
                        "placeholder exfiltration blocked in request body for slot {slot}"
                    )))));
                }
                if let Some(trailers) = frame.trailers_ref()
                    && let Err(slot) = this.scan_trailers(trailers)
                {
                    return Poll::Ready(Some(Err(EgressError::Denied(format!(
                        "placeholder exfiltration blocked in request trailers for slot {slot}"
                    )))));
                }
                Poll::Ready(Some(Ok(frame)))
            }
        }
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }
}
