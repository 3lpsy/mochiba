use std::collections::HashMap;
use std::sync::Arc;

use eventsource_stream::{Event, EventStreamError};
use futures_util::{Stream, StreamExt};
use serde_json::Value;
use tokio::sync::{Mutex, oneshot};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::McpError;

pub(super) type PendingMap = Arc<Mutex<HashMap<String, oneshot::Sender<Result<Value, McpError>>>>>;

pub(super) struct ActiveSseConnection {
    pub post_url: Url,
    pub pending: PendingMap,
    pub cancel: CancellationToken,
    pub reader_task: JoinHandle<()>,
}

impl Drop for ActiveSseConnection {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.reader_task.abort();
    }
}

pub(super) fn spawn_sse_reader<S>(mut stream: S, post_url: Url) -> ActiveSseConnection
where
    S: Stream<Item = Result<Event, EventStreamError<McpError>>> + Send + Unpin + 'static,
{
    let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));
    let pending_reader = Arc::clone(&pending);
    let cancel = CancellationToken::new();
    let cancel_reader = cancel.clone();
    let reader_task = tokio::spawn(async move {
        loop {
            let next = tokio::select! {
                () = cancel_reader.cancelled() => break,
                item = stream.next() => item,
            };
            let Some(Ok(event)) = next else {
                break;
            };
            if event.event != "message" && !event.event.is_empty() {
                continue;
            }
            let Ok(value) = serde_json::from_str::<Value>(event.data.trim()) else {
                continue;
            };
            // Only correlate JSON-RPC responses (never server-initiated requests with colliding IDs).
            if value.get("result").is_none() && value.get("error").is_none() {
                continue;
            }
            if let Some(id_key) = value
                .get("id")
                .and_then(|id| serde_json::to_string(id).ok())
                && let Some(tx) = pending_reader.lock().await.remove(&id_key)
            {
                let _ = tx.send(Ok(value));
            }
        }
        let mut map = pending_reader.lock().await;
        for (_, tx) in map.drain() {
            let _ = tx.send(Err(McpError::Upstream("SSE stream disconnected".into())));
        }
    });
    ActiveSseConnection {
        post_url,
        pending,
        cancel,
        reader_task,
    }
}
