use std::collections::BTreeMap;
use std::sync::{Arc, Mutex as StdMutex};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use orch_runtime::{ProcessExit, RuntimeError};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::unix::OwnedReadHalf;
use tokio::sync::{mpsc, oneshot, watch};

use super::protocol::SupervisorEvent;

pub(crate) const MAX_FRAME_BYTES: usize = 256 * 1024;
const MAX_GUEST_ERROR_CHARS: usize = 256;

pub(super) struct PtyChannelEntry {
    pub(super) open_tx: Option<oneshot::Sender<Result<(), String>>>,
    pub(super) output_tx: mpsc::Sender<Bytes>,
}

pub(super) type PtyMap = Arc<StdMutex<BTreeMap<String, PtyChannelEntry>>>;

pub(super) async fn run_reader_loop(
    mut reader: BufReader<OwnedReadHalf>,
    stdout_tx: mpsc::Sender<Bytes>,
    stderr_tx: mpsc::Sender<Bytes>,
    exit_tx: watch::Sender<Option<Result<ProcessExit, String>>>,
    ptys: PtyMap,
) {
    let mut line = Vec::new();
    loop {
        line.clear();
        let count = match read_bounded_line(&mut reader, &mut line, MAX_FRAME_BYTES).await {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) => {
                let _ = exit_tx.send(Some(Err(sanitize_guest_message(&error.to_string()))));
                break;
            }
        };
        if count == 0 {
            break;
        }
        let event: SupervisorEvent = match serde_json::from_slice(&line) {
            Ok(event) => event,
            Err(error) => {
                let _ = exit_tx.send(Some(Err(format!(
                    "invalid guest supervisor frame: {}",
                    sanitize_guest_message(&error.to_string())
                ))));
                break;
            }
        };
        if handle_event(event, &stdout_tx, &stderr_tx, &exit_tx, &ptys).await {
            break;
        }
    }
    if let Ok(mut map) = ptys.lock() {
        for (_, mut entry) in std::mem::take(&mut *map) {
            if let Some(open_tx) = entry.open_tx.take() {
                let _ = open_tx.send(Err("guest supervisor disconnected".to_owned()));
            }
        }
    }
}

async fn handle_event(
    event: SupervisorEvent,
    stdout_tx: &mpsc::Sender<Bytes>,
    stderr_tx: &mpsc::Sender<Bytes>,
    exit_tx: &watch::Sender<Option<Result<ProcessExit, String>>>,
    ptys: &PtyMap,
) -> bool {
    match event {
        SupervisorEvent::Stdout { data } if !data.is_empty() => {
            stdout_tx.send(Bytes::from(data)).await.is_err()
        }
        SupervisorEvent::Stderr { data } if !data.is_empty() => {
            stderr_tx.send(Bytes::from(data)).await.is_err()
        }
        SupervisorEvent::Stdout { .. } | SupervisorEvent::Stderr { .. } => false,
        SupervisorEvent::Exited { code, signal } => {
            let exit = ProcessExit {
                code,
                signal,
                is_success: code == Some(0) && signal.is_none(),
            };
            let _ = exit_tx.send(Some(Ok(exit)));
            true
        }
        SupervisorEvent::Error { message } => {
            let _ = exit_tx.send(Some(Err(format!(
                "guest supervisor error: {}",
                sanitize_guest_message(&message)
            ))));
            true
        }
        SupervisorEvent::PtyOpened { pty_id } => {
            if let Ok(mut map) = ptys.lock()
                && let Some(entry) = map.get_mut(&pty_id)
                && let Some(open_tx) = entry.open_tx.take()
            {
                let _ = open_tx.send(Ok(()));
            }
            false
        }
        SupervisorEvent::PtyOutput {
            pty_id,
            data_base64,
        } => {
            // Non-blocking try_send keeps a stalled terminal from blocking harness stdio/exit.
            if let Ok(decoded) = BASE64.decode(data_base64.as_bytes())
                && !decoded.is_empty()
                && let Ok(map) = ptys.lock()
                && let Some(entry) = map.get(&pty_id)
            {
                let _ = entry.output_tx.try_send(Bytes::from(decoded));
            }
            false
        }
        SupervisorEvent::PtyClosed { pty_id, .. } => {
            if let Ok(mut map) = ptys.lock() {
                map.remove(&pty_id);
            }
            false
        }
        SupervisorEvent::PtyError { pty_id, message } => {
            let sanitized = sanitize_guest_message(&message);
            if let Ok(mut map) = ptys.lock()
                && let Some(mut entry) = map.remove(&pty_id)
                && let Some(open_tx) = entry.open_tx.take()
            {
                let _ = open_tx.send(Err(sanitized));
            }
            false
        }
    }
}

pub(super) fn sanitize_guest_message(raw: &str) -> String {
    raw.chars()
        .filter(|ch| !ch.is_control() || *ch == ' ')
        .take(MAX_GUEST_ERROR_CHARS)
        .collect()
}

pub(crate) async fn read_bounded_line<R: AsyncBufReadExt + Unpin>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> Result<usize, RuntimeError> {
    let mut total = 0_usize;
    loop {
        let available = reader
            .fill_buf()
            .await
            .map_err(|error| RuntimeError::io("read Firecracker vsock event", error))?;
        if available.is_empty() {
            return Ok(total);
        }
        if let Some(pos) = available.iter().position(|byte| *byte == b'\n') {
            let take = pos + 1;
            if total + take > max_bytes {
                return Err(RuntimeError::OutputTooLarge);
            }
            buf.extend_from_slice(&available[..pos]);
            reader.consume(take);
            return Ok(total + take);
        }
        let len = available.len();
        if total + len > max_bytes {
            return Err(RuntimeError::OutputTooLarge);
        }
        buf.extend_from_slice(available);
        reader.consume(len);
        total += len;
    }
}
