use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use bytes::Bytes;
use futures_util::StreamExt;
use orch_runtime::RuntimeError;
use serde::Deserialize;
use tokio::sync::{Mutex, Notify, mpsc};

use super::handle::{KubernetesProcess, ProcessParams, StdinState};
use crate::ws::{
    AttachConnection, CHANNEL_ERROR, CHANNEL_STDERR, CHANNEL_STDOUT, FrameReader, WsFrame,
    send_client_frame,
};

const STREAM_CHANNEL_CAPACITY: usize = 64;

/// Non-blocking bounded ring buffer so unread stderr never stalls stdout or WebSocket Ping/Pong.
pub(super) struct StderrRing {
    state: std::sync::Mutex<StderrState>,
    notify: Notify,
}

struct StderrState {
    queue: VecDeque<Bytes>,
    is_closed: bool,
}

impl StderrRing {
    fn new(is_closed: bool) -> Arc<Self> {
        Arc::new(Self {
            state: std::sync::Mutex::new(StderrState {
                queue: VecDeque::new(),
                is_closed,
            }),
            notify: Notify::new(),
        })
    }

    fn push(&self, chunk: Bytes) {
        if let Ok(mut guard) = self.state.lock() {
            if guard.queue.len() >= STREAM_CHANNEL_CAPACITY {
                guard.queue.pop_front();
            }
            guard.queue.push_back(chunk);
        }
        self.notify.notify_one();
    }

    fn close(&self) {
        if let Ok(mut guard) = self.state.lock() {
            guard.is_closed = true;
        }
        self.notify.notify_waiters();
    }

    pub(super) async fn pop(&self) -> Option<Bytes> {
        loop {
            let notified = self.notify.notified();
            {
                let Ok(mut guard) = self.state.lock() else {
                    return None;
                };
                if let Some(chunk) = guard.queue.pop_front() {
                    return Some(chunk);
                }
                if guard.is_closed {
                    return None;
                }
            }
            notified.await;
        }
    }
}

#[derive(Deserialize)]
struct AttachStatus {
    #[serde(default)]
    status: String,
    #[serde(default)]
    message: String,
}

impl KubernetesProcess {
    pub(crate) fn from_attach(params: ProcessParams, attach: AttachConnection) -> Arc<Self> {
        let (stdout_tx, stdout_rx) = mpsc::channel(STREAM_CHANNEL_CAPACITY);
        let stderr = StderrRing::new(false);
        let stderr_writer = Arc::clone(&stderr);
        let writer = Arc::new(Mutex::new(attach.writer));
        let pong_writer = Arc::clone(&writer);
        let mut reader = attach.reader;
        let mut frames = FrameReader::new(attach.buffered);
        let task = tokio::spawn(async move {
            loop {
                match frames.next_frame(&mut reader).await {
                    Ok(Some(WsFrame::Binary(payload))) => {
                        if payload.len() <= 1 {
                            continue;
                        }
                        let channel = payload[0];
                        let data = payload.slice(1..);
                        if channel == CHANNEL_STDOUT {
                            if stdout_tx.send(Ok(data)).await.is_err() {
                                break;
                            }
                        } else if channel == CHANNEL_STDERR {
                            stderr_writer.push(data);
                        } else if channel == CHANNEL_ERROR
                            && let Some(err) = parse_attach_error(&data)
                        {
                            let _ = stdout_tx.send(Err(err)).await;
                            break;
                        }
                    }
                    Ok(Some(WsFrame::Ping(data))) => {
                        let mut guard = pong_writer.lock().await;
                        let _ = send_client_frame(&mut *guard, 0xa, &data).await;
                    }
                    Ok(Some(WsFrame::Close) | None) => break,
                    Err(error) => {
                        let _ = stdout_tx.send(Err(error)).await;
                        break;
                    }
                }
            }
            stderr_writer.close();
        });
        Arc::new(Self {
            id: params.id,
            namespace: params.namespace,
            pod_name: params.pod_name,
            pod_uid: params.pod_uid,
            secret_name: params.secret_name,
            network_policy_name: params.network_policy_name,
            workspace_secret_name: params.workspace_secret_name,
            endpoints: params.endpoints,
            port_forward: params.port_forward,
            client: params.client,
            termination_grace_seconds: params.termination_grace_seconds,
            poll_interval: params.poll_interval,
            stdin: Mutex::new(StdinState::Attached {
                writer,
                is_v5: attach.is_v5,
            }),
            stdout: Mutex::new(stdout_rx),
            stderr,
            exit: Mutex::new(None),
            is_killed: AtomicBool::new(false),
            reader_abort: std::sync::Mutex::new(Some(task.abort_handle())),
        })
    }

    pub(crate) fn from_log_stream(
        params: ProcessParams,
        response: Option<reqwest::Response>,
    ) -> Arc<Self> {
        let (stdout_tx, stdout_rx) = mpsc::channel(STREAM_CHANNEL_CAPACITY);
        let stderr = StderrRing::new(true);
        let abort = response.map(|response| {
            tokio::spawn(async move {
                let mut stream = response.bytes_stream();
                while let Some(item) = stream.next().await {
                    match item {
                        Ok(chunk) if !chunk.is_empty() => {
                            if stdout_tx.send(Ok(chunk)).await.is_err() {
                                break;
                            }
                        }
                        Ok(_) => {}
                        Err(_) => {
                            let _ = stdout_tx
                                .send(Err(RuntimeError::Backend(
                                    "Kubernetes pod log stream failed".into(),
                                )))
                                .await;
                            break;
                        }
                    }
                }
            })
            .abort_handle()
        });
        Arc::new(Self {
            id: params.id,
            namespace: params.namespace,
            pod_name: params.pod_name,
            pod_uid: params.pod_uid,
            secret_name: params.secret_name,
            network_policy_name: params.network_policy_name,
            workspace_secret_name: params.workspace_secret_name,
            endpoints: params.endpoints,
            port_forward: params.port_forward,
            client: params.client,
            termination_grace_seconds: params.termination_grace_seconds,
            poll_interval: params.poll_interval,
            stdin: Mutex::new(StdinState::Unsupported),
            stdout: Mutex::new(stdout_rx),
            stderr,
            exit: Mutex::new(None),
            is_killed: AtomicBool::new(false),
            reader_abort: std::sync::Mutex::new(abort),
        })
    }
}

fn parse_attach_error(data: &[u8]) -> Option<RuntimeError> {
    let status: AttachStatus = serde_json::from_slice(data).ok()?;
    if status.status.eq_ignore_ascii_case("success") {
        return None;
    }
    let detail = if status.message.trim().is_empty() {
        "Kubernetes attach stream returned an error status".to_owned()
    } else {
        format!("Kubernetes attach error: {}", status.message.trim())
    };
    Some(RuntimeError::Backend(detail))
}
