//! Host stub for [`EventSourceStream`] so non-WASM workspace builds and tests compile cleanly.

use std::pin::Pin;
use std::task::{Context, Poll};

use futures_util::Stream;

use super::SseFrame;
use crate::ApiError;

/// Host placeholder for the browser `EventSource` stream.
pub struct EventSourceStream;

impl EventSourceStream {
    pub fn open(_url: &str, _event_names: &[&'static str]) -> Result<Self, ApiError> {
        Err(ApiError::BrowserRequired)
    }

    pub fn close(&self) {}

    /// Awaits the next [`SseFrame`] without requiring callers to import `StreamExt`.
    pub async fn next_frame(&mut self) -> Option<SseFrame> {
        futures_util::StreamExt::next(self).await
    }
}

impl Stream for EventSourceStream {
    type Item = SseFrame;

    fn poll_next(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Poll::Ready(None)
    }
}

impl Drop for EventSourceStream {
    fn drop(&mut self) {}
}
