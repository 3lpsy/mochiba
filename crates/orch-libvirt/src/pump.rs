use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use orch_runtime::{ProcessExit, RuntimeError};
use tokio::sync::{Mutex, mpsc, watch};

use crate::portforward::{PortStreams, PortWaiters};
use crate::pty::{PtyOutputs, PtyWaiters};
use crate::supervisor::{
    SupervisorEvent, SupervisorReader, SupervisorRequest, SupervisorWriter, decode_chunk,
};

const PORT_CLOSE_SEND_TIMEOUT: Duration = Duration::from_secs(1);

#[allow(clippy::too_many_arguments)]
pub(crate) async fn pump_supervisor_events(
    mut reader: Box<dyn SupervisorReader>,
    writer: Arc<Mutex<Option<Box<dyn SupervisorWriter>>>>,
    stdout_tx: mpsc::Sender<Bytes>,
    stderr_tx: mpsc::Sender<Bytes>,
    exit_tx: watch::Sender<Option<ProcessExit>>,
    pty_waiters: PtyWaiters,
    pty_outputs: PtyOutputs,
    port_waiters: PortWaiters,
    port_streams: PortStreams,
) {
    loop {
        match reader.recv_event().await {
            Ok(Some(SupervisorEvent::Stdout { data_base64 })) => {
                if let Ok(bytes) = decode_chunk(&data_base64) {
                    let _ = stdout_tx.try_send(Bytes::from(bytes));
                }
            }
            Ok(Some(SupervisorEvent::Stderr { data_base64 })) => {
                if let Ok(bytes) = decode_chunk(&data_base64) {
                    let _ = stderr_tx.try_send(Bytes::from(bytes));
                }
            }
            Ok(Some(SupervisorEvent::PtyOpened { pty_id })) => {
                if let Some(waiter) = pty_waiters.lock().await.remove(&pty_id) {
                    let _ = waiter.send(Ok(()));
                }
            }
            Ok(Some(SupervisorEvent::PtyOutput {
                pty_id,
                data_base64,
            })) => {
                if let Ok(bytes) = decode_chunk(&data_base64)
                    && let Some(tx) = pty_outputs.lock().await.get(&pty_id).cloned()
                {
                    let _ = tx.try_send(Bytes::from(bytes));
                }
            }
            Ok(Some(SupervisorEvent::PtyClosed { pty_id })) => {
                pty_outputs.lock().await.remove(&pty_id);
                if let Some(waiter) = pty_waiters.lock().await.remove(&pty_id) {
                    let _ = waiter.send(Err(RuntimeError::Backend("guest PTY closed".into())));
                }
            }
            Ok(Some(SupervisorEvent::PortOpened { stream_id })) => {
                if let Some(waiter) = port_waiters.lock().await.remove(&stream_id) {
                    let _ = waiter.send(Ok(()));
                }
            }
            Ok(Some(SupervisorEvent::PortData {
                stream_id,
                data_base64,
            })) => {
                handle_port_data(&stream_id, &data_base64, &port_streams, &writer).await;
            }
            Ok(Some(SupervisorEvent::PortClose { stream_id })) => {
                port_streams.lock().await.remove(&stream_id);
            }
            Ok(Some(SupervisorEvent::PortError { stream_id, message })) => {
                port_streams.lock().await.remove(&stream_id);
                if let Some(waiter) = port_waiters.lock().await.remove(&stream_id) {
                    let _ = waiter.send(Err(RuntimeError::Backend(message)));
                }
            }
            Ok(Some(SupervisorEvent::Exited { code, signal })) => {
                let exit = ProcessExit {
                    code,
                    signal,
                    is_success: code == Some(0) && signal.is_none(),
                };
                let _ = exit_tx.send(Some(exit));
                break;
            }
            Ok(Some(SupervisorEvent::Error { .. } | SupervisorEvent::Ready { .. })) => {}
            Ok(None) | Err(_) => {
                let _ = exit_tx.send(Some(ProcessExit {
                    code: None,
                    signal: None,
                    is_success: false,
                }));
                break;
            }
        }
    }
    pty_outputs.lock().await.clear();
    pty_waiters.lock().await.clear();
    port_streams.lock().await.clear();
    port_waiters.lock().await.clear();
}

/// Fail-closed on backpressure or invalid payload instead of silently dropping TCP bytes.
async fn handle_port_data(
    stream_id: &str,
    data_base64: &str,
    port_streams: &PortStreams,
    writer: &Arc<Mutex<Option<Box<dyn SupervisorWriter>>>>,
) {
    let Ok(bytes) = decode_chunk(data_base64) else {
        close_stream_on_failure(stream_id, port_streams, writer).await;
        return;
    };
    let tx = port_streams.lock().await.get(stream_id).cloned();
    let Some(tx) = tx else { return };
    if tx.try_send(Bytes::from(bytes)).is_err() {
        close_stream_on_failure(stream_id, port_streams, writer).await;
    }
}

async fn close_stream_on_failure(
    stream_id: &str,
    port_streams: &PortStreams,
    writer: &Arc<Mutex<Option<Box<dyn SupervisorWriter>>>>,
) {
    port_streams.lock().await.remove(stream_id);
    let writer = Arc::clone(writer);
    let sid = stream_id.to_owned();
    tokio::spawn(async move {
        let _ = tokio::time::timeout(PORT_CLOSE_SEND_TIMEOUT, async {
            let mut guard = writer.lock().await;
            if let Some(sink) = guard.as_mut() {
                let _ = sink
                    .send_request(&SupervisorRequest::PortClose { stream_id: sid })
                    .await;
            }
        })
        .await;
    });
}
