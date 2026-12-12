use std::collections::VecDeque;
use std::sync::Arc;

use gatehouse_wire::HarnessKind;
use orch_acp_wire::{Frame, Id};
use orch_driver::DriverError;
use orch_jsonl::{LineDecoder, encode_json_line};
use orch_runtime::RunningProcess;
use serde_json::{Value, json};
use tokio::sync::Mutex;

pub(crate) const HARNESS: HarnessKind = HarnessKind::Acp;
const LINE_LIMIT: usize = 2 * 1024 * 1024;

pub(crate) fn invalid(reason: &'static str) -> DriverError {
    DriverError::protocol(HARNESS, reason)
}

pub(crate) struct Transport {
    pub process: Arc<dyn RunningProcess>,
    reader: Mutex<Reader>,
    writer: Mutex<()>,
}

struct Reader {
    decoder: LineDecoder,
    lines: VecDeque<Vec<u8>>,
}

impl Transport {
    pub fn new(process: Arc<dyn RunningProcess>) -> Result<Self, DriverError> {
        let stderr = Arc::clone(&process);
        tokio::spawn(async move { while let Ok(Some(_)) = stderr.read_stderr().await {} });
        Ok(Self {
            process,
            reader: Mutex::new(Reader {
                decoder: LineDecoder::new(LINE_LIMIT)
                    .map_err(|_| invalid("invalid ACP line limit"))?,
                lines: VecDeque::new(),
            }),
            writer: Mutex::new(()),
        })
    }

    pub async fn send(&self, value: Value) -> Result<(), DriverError> {
        let bytes =
            encode_json_line(&value, LINE_LIMIT).map_err(|_| invalid("ACP message too large"))?;
        let _writer = self.writer.lock().await;
        self.process.write_stdin(&bytes).await?;
        Ok(())
    }

    pub async fn next(&self) -> Result<Option<Frame>, DriverError> {
        let mut reader = self.reader.lock().await;
        loop {
            if let Some(line) = reader.lines.pop_front() {
                return Frame::parse(&line)
                    .map(Some)
                    .map_err(|_| invalid("malformed ACP envelope"));
            }
            let Some(chunk) = self.process.read_stdout().await? else {
                reader
                    .decoder
                    .ensure_finished()
                    .map_err(|_| invalid("incomplete ACP frame"))?;
                return Ok(None);
            };
            let lines = reader
                .decoder
                .push(&chunk)
                .map_err(|_| invalid("invalid ACP framing"))?;
            reader.lines.extend(lines);
        }
    }

    pub async fn request(&self, id: i64, method: &str, params: Value) -> Result<(), DriverError> {
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await
    }

    pub async fn reply(&self, id: &Id, result: Value) -> Result<(), DriverError> {
        self.send(json!({"jsonrpc":"2.0","id":id,"result":result}))
            .await
    }

    pub async fn unsupported(&self, id: &Id) -> Result<(), DriverError> {
        self.send(
            json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not supported"}}),
        )
        .await
    }
}
