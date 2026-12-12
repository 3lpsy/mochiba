use gatehouse_wire::{EnsureValid, HarnessEvent, HarnessKind, SessionStatus};
use orch_claude_wire::ClaudeOutput;
use orch_driver::DriverError;

use super::commands::protocol_error;
use super::session::ClaudeSession;
use crate::session::normalize::normalize_output;

impl ClaudeSession {
    pub(super) async fn read_next(&self) -> Result<Option<HarnessEvent>, DriverError> {
        let mut reader = self.reader.lock().await;
        loop {
            if let Some(event) = reader.events.pop_front() {
                return Ok(Some(event));
            }
            if reader.is_finished {
                let is_closed = self.state.lock().await.is_closed();
                if is_closed || reader.is_disconnect_emitted {
                    return Ok(None);
                }
                reader.is_disconnect_emitted = true;
                return Ok(Some(HarnessEvent::Status {
                    status: SessionStatus::Disconnected,
                }));
            }
            let Some(chunk) = self.process.read_stdout().await? else {
                reader
                    .decoder
                    .ensure_finished()
                    .map_err(|error| frame_error(&error))?;
                reader.is_finished = true;
                continue;
            };
            if chunk.len() > self.max_line_bytes {
                return Err(DriverError::protocol(
                    HarnessKind::Claude,
                    "stdout chunk exceeded the JSONL memory limit",
                ));
            }
            let lines = reader
                .decoder
                .push(&chunk)
                .map_err(|error| frame_error(&error))?;
            for line in lines {
                let output = ClaudeOutput::decode(&line, self.max_line_bytes)
                    .map_err(|error| protocol_error(&error))?;
                if let ClaudeOutput::Init(init) = &output {
                    let mut controls = self.controls.lock().await;
                    if controls.model.is_none() && init.model() != "unknown" {
                        controls.model = Some(init.model().to_owned());
                    }
                }
                if let Some(event) = self.catalog_response(&output).await {
                    reader.events.push_back(event);
                    reader
                        .events
                        .push_back(self.controls.lock().await.capabilities());
                    continue;
                }
                if let Some(event) = self.controls_response(&output).await {
                    reader.events.push_back(event);
                    continue;
                }
                if let Some(event) = self.model_response(&output).await {
                    reader.events.push_back(event);
                    reader
                        .events
                        .push_back(self.controls.lock().await.capabilities());
                    continue;
                }
                let normalized = {
                    let mut state = self.state.lock().await;
                    normalize_output(&mut state, &output)?
                };
                if let Some(response) = normalized.response {
                    self.write(response).await?;
                }
                for event in normalized.events {
                    event.ensure_valid()?;
                    reader.events.push_back(event);
                }
            }
        }
    }
}

fn frame_error(error: &orch_jsonl::FrameError) -> DriverError {
    DriverError::protocol(HarnessKind::Claude, error.to_string())
}
