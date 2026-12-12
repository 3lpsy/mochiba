use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use orch_codex_wire::{IncomingMessage, MAX_JSON_LINE_BYTES, RpcId, error_response};
use orch_driver::DriverError;
use orch_jsonl::{LineDecoder, encode_json_line};
use orch_runtime::RunningProcess;
use serde::Serialize;
use serde_json::Value;
use tokio::sync::Mutex;
use tokio::time::timeout;

use crate::version::harness;

const MAX_HANDSHAKE_NOTIFICATIONS: usize = 1_024;

pub(crate) struct Protocol {
    process: Arc<dyn RunningProcess>,
    diagnostics: crate::diagnostics::StderrDiagnostics,
    reader: Mutex<Reader>,
    writer: Mutex<()>,
}

struct Reader {
    decoder: LineDecoder,
    lines: VecDeque<Vec<u8>>,
    is_eof: bool,
}

impl Protocol {
    pub(crate) fn new(process: Arc<dyn RunningProcess>) -> Result<Self, DriverError> {
        let decoder = LineDecoder::new(MAX_JSON_LINE_BYTES)
            .map_err(|error| DriverError::protocol(harness(), error.to_string()))?;
        Ok(Self {
            diagnostics: crate::diagnostics::StderrDiagnostics::spawn(Arc::clone(&process)),
            process,
            reader: Mutex::new(Reader {
                decoder,
                lines: VecDeque::new(),
                is_eof: false,
            }),
            writer: Mutex::new(()),
        })
    }

    pub(crate) fn process(&self) -> &Arc<dyn RunningProcess> {
        &self.process
    }

    pub(crate) async fn send<T: Serialize>(&self, message: &T) -> Result<(), DriverError> {
        let encoded = encode_json_line(message, MAX_JSON_LINE_BYTES)
            .map_err(|error| DriverError::protocol(harness(), error.to_string()))?;
        let _guard = self.writer.lock().await;
        self.process.write_stdin(&encoded).await?;
        Ok(())
    }

    pub(crate) async fn next(&self) -> Result<Option<IncomingMessage>, DriverError> {
        let mut reader = self.reader.lock().await;
        loop {
            if let Some(line) = reader.lines.pop_front() {
                return IncomingMessage::parse(&line)
                    .map(Some)
                    .map_err(|error| DriverError::protocol(harness(), error.to_string()));
            }
            if reader.is_eof {
                return Ok(None);
            }
            if let Some(chunk) = self.process.read_stdout().await? {
                let lines = reader
                    .decoder
                    .push(&chunk)
                    .map_err(|error| DriverError::protocol(harness(), error.to_string()))?;
                reader.lines.extend(lines);
            } else {
                reader
                    .decoder
                    .ensure_finished()
                    .map_err(|error| DriverError::protocol(harness(), error.to_string()))?;
                reader.is_eof = true;
            }
        }
    }

    pub(crate) async fn response(
        &self,
        expected: &RpcId,
        backlog: &mut VecDeque<IncomingMessage>,
        duration: Duration,
    ) -> Result<Value, DriverError> {
        timeout(duration, self.response_inner(expected, backlog))
            .await
            .map_err(|_| DriverError::Timeout(harness()))?
    }

    async fn response_inner(
        &self,
        expected: &RpcId,
        backlog: &mut VecDeque<IncomingMessage>,
    ) -> Result<Value, DriverError> {
        loop {
            match self.next().await? {
                Some(IncomingMessage::Response { id, result }) if &id == expected => {
                    return Ok(result);
                }
                Some(IncomingMessage::Error { id, error }) if &id == expected => {
                    tracing::warn!(
                        rpc_code = error.code,
                        "Codex rejected a startup RPC request"
                    );
                    return Err(DriverError::protocol(
                        harness(),
                        format!("request failed with code {}: {}", error.code, error.message),
                    ));
                }
                Some(IncomingMessage::Notification { method, params }) => {
                    if backlog.len() >= MAX_HANDSHAKE_NOTIFICATIONS {
                        return Err(DriverError::protocol(
                            harness(),
                            "too many notifications arrived during handshake",
                        ));
                    }
                    backlog.push_back(IncomingMessage::Notification { method, params });
                }
                Some(IncomingMessage::Request(request)) => {
                    let response = error_response(&request.id, -32_601, "Method not supported")
                        .map_err(|error| DriverError::protocol(harness(), error.to_string()))?;
                    self.send(&response).await?;
                    return Err(DriverError::protocol(
                        harness(),
                        format!(
                            "server requested unsupported method {} during handshake",
                            request.method
                        ),
                    ));
                }
                Some(IncomingMessage::Response { .. } | IncomingMessage::Error { .. }) => {
                    return Err(DriverError::protocol(
                        harness(),
                        "received an unknown response id during handshake",
                    ));
                }
                None => {
                    tracing::warn!(
                        reason = "app_server_disconnected",
                        "Codex exited before completing startup"
                    );
                    return Err(DriverError::protocol(
                        harness(),
                        "app-server disconnected before responding",
                    ));
                }
            }
        }
    }

    pub(crate) async fn report_startup_failure(&self) {
        self.diagnostics.report(&self.process).await;
    }
}
