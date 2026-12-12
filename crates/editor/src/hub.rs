use crate::EditorAccess as _;
use gatehouse_wire::{EditorEvent, EditorOperation, EditorRequest, RequestId};
use mochiba_state::{
    Gatehouse, ServerError,
    editor::{Lease, Stream},
};
use mochiba_terminal::TerminalConnections as _;
use std::{future::Future, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::mpsc,
};

pub trait EditorStreams {
    fn editor_event(
        &self,
        machine: &str,
        connection: RequestId,
        event: EditorEvent,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn editor_stream(
        &self,
        lease: Arc<Lease>,
    ) -> impl Future<Output = Result<tokio::io::DuplexStream, ServerError>> + Send;
}

impl EditorStreams for Gatehouse {
    async fn editor_event(
        &self,
        machine: &str,
        connection: RequestId,
        event: EditorEvent,
    ) -> Result<(), ServerError> {
        let mut hub = self.editors.lock().await;
        let Some(stream) = hub.streams.get(&event.stream_id) else {
            return Ok(());
        };
        if stream.lease.machine != machine
            || stream.lease.connection != connection
            || stream.lease.session != event.session_id
        {
            return Err(ServerError::Forbidden);
        }
        if stream.output.try_send(event.operation).is_err() {
            hub.streams.remove(&event.stream_id);
        }
        Ok(())
    }
    async fn editor_stream(
        &self,
        lease: Arc<Lease>,
    ) -> Result<tokio::io::DuplexStream, ServerError> {
        self.ensure_editor_lease(&lease).await?;
        let sender = self.editor_sender(&lease.machine, lease.connection).await?;
        let id = RequestId::new();
        let request = |operation| {
            orch_control::ServerMessage::Editor(EditorRequest {
                stream_id: id,
                session_id: lease.session,
                actor_id: lease.actor,
                operation,
            })
        };
        let cleanup_scope = self.http.track()?;
        let (output, mut receive) = mpsc::channel(32);
        {
            let mut hub = self.editors.lock().await;
            if hub.streams.len() >= 256 {
                return Err(ServerError::Unavailable);
            }
            hub.streams.insert(
                id,
                Stream {
                    lease: lease.clone(),
                    output,
                },
            );
        }
        let cleanup_server = self.clone();
        let cleanup = Box::pin(gatehouse_telemetry::in_current_context(async move {
            cleanup_server.editors.lock().await.streams.remove(&id);
        }));
        let guard = StreamGuard {
            cleanup_scope: Some(cleanup_scope),
            cleanup: Some(cleanup),
            sender: sender.clone(),
            close: request(EditorOperation::Close),
        };
        if sender.try_send(request(EditorOperation::Open)).is_err() {
            self.editors.lock().await.streams.remove(&id);
            return Err(ServerError::Unavailable);
        }
        let ready = tokio::time::timeout(Duration::from_secs(40), receive.recv()).await;
        if !matches!(ready, Ok(Some(EditorOperation::Open))) {
            self.editors.lock().await.streams.remove(&id);
            let _ = sender.try_send(request(EditorOperation::Close));
            return Err(ServerError::Unavailable);
        }
        let (browser, mut tunnel) = tokio::io::duplex(131_072);
        let server = self.clone();
        self.http.spawn(async move {
            let _guard = guard;
            let request = |operation| {
                orch_control::ServerMessage::Editor(EditorRequest {
                    stream_id: id,
                    session_id: lease.session,
                    actor_id: lease.actor,
                    operation,
                })
            };
            let mut buffer = vec![0; 32768];
            let mut tick = tokio::time::interval(Duration::from_secs(1));
            loop {
                tokio::select! {
                    _ = tick.tick() => if server.ensure_editor_lease(&lease).await.is_err() {
                        server.ensure_unused_editor_stopped(&lease).await;break;
                    },
                    result = tunnel.read(&mut buffer) => {
                        let Ok(count) = result else {break;};
                        if count == 0 {break;}
                        if !matches!(tokio::time::timeout(Duration::from_secs(15),sender.send(request(EditorOperation::Data{bytes:buffer[..count].to_vec()}))).await,Ok(Ok(()))) {break;}
                    }
                    event = receive.recv() => match event {
                        Some(EditorOperation::Data{bytes}) => if !matches!(tokio::time::timeout(Duration::from_secs(15),tunnel.write_all(&bytes)).await,Ok(Ok(()))) {break;},
                        _ => break,
                    },
                }
            }
            server.editors.lock().await.streams.remove(&id);
            let _ = sender.send(request(EditorOperation::Close)).await;
        })?;
        Ok(browser)
    }
}

struct StreamGuard {
    cleanup_scope: Option<tokio_util::task::task_tracker::TaskTrackerToken>,
    cleanup: Option<std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>>,
    sender: mpsc::Sender<orch_control::ServerMessage>,
    close: orch_control::ServerMessage,
}
impl Drop for StreamGuard {
    fn drop(&mut self) {
        let _ = self.sender.try_send(self.close.clone());
        if let (Some(scope), Some(cleanup)) = (self.cleanup_scope.take(), self.cleanup.take()) {
            mochiba_http_lifecycle::HttpLifecycle::complete(scope, cleanup);
        }
    }
}
