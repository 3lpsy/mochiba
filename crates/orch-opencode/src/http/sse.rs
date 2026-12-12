use std::pin::Pin;

use futures_util::{Stream, StreamExt};
use orch_driver::DriverError;
use reqwest::Response;

use crate::error;
use orch_opencode_wire::{MAX_SSE_BUFFER_BYTES, MAX_SSE_EVENT_BYTES};

type ByteStream =
    Pin<Box<dyn Stream<Item = Result<bytes::Bytes, reqwest::Error>> + Send + 'static>>;

pub(crate) struct SseStream {
    stream: ByteStream,
    buffer: Vec<u8>,
    data: Vec<u8>,
}

impl SseStream {
    pub(super) fn from_response(response: Response) -> Result<Self, DriverError> {
        let is_event_stream = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.starts_with("text/event-stream"));
        if !is_event_stream {
            return Err(error::protocol(
                "OpenCode event endpoint did not return an SSE stream",
            ));
        }
        Ok(Self {
            stream: Box::pin(response.bytes_stream()),
            buffer: Vec::new(),
            data: Vec::new(),
        })
    }

    pub(crate) async fn next_data(&mut self) -> Result<Option<Vec<u8>>, DriverError> {
        loop {
            while let Some(newline) = self.buffer.iter().position(|byte| *byte == b'\n') {
                let mut line: Vec<u8> = self.buffer.drain(..=newline).collect();
                line.pop();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                if line.len() > MAX_SSE_EVENT_BYTES {
                    return Err(oversized());
                }
                if line.is_empty() {
                    if !self.data.is_empty() {
                        self.data.pop();
                        return Ok(Some(std::mem::take(&mut self.data)));
                    }
                    continue;
                }
                if let Some(value) = line.strip_prefix(b"data:") {
                    let value = value.strip_prefix(b" ").unwrap_or(value);
                    if self.data.len().saturating_add(value.len() + 1) > MAX_SSE_EVENT_BYTES {
                        return Err(oversized());
                    }
                    self.data.extend_from_slice(value);
                    self.data.push(b'\n');
                }
            }
            let Some(chunk) = self.stream.next().await else {
                return Ok(None);
            };
            let chunk = chunk.map_err(|_| error::http("event stream"))?;
            if chunk.len() > MAX_SSE_BUFFER_BYTES
                || self.buffer.len().saturating_add(chunk.len()) > MAX_SSE_BUFFER_BYTES
            {
                return Err(oversized());
            }
            self.buffer.extend_from_slice(&chunk);
        }
    }
}

fn oversized() -> DriverError {
    error::protocol(format!(
        "OpenCode SSE event exceeded its {MAX_SSE_EVENT_BYTES}-byte limit"
    ))
}
