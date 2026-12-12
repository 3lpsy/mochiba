use gatehouse_wire::{ActorId, EditorEvent, EditorOperation, EditorRequest, RequestId, SessionId};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::mpsc,
    task::JoinSet,
};

#[derive(Default)]
pub(super) struct EditorStreams {
    streams: BTreeMap<RequestId, (ActorId, SessionId, mpsc::Sender<EditorOperation>)>,
    tasks: JoinSet<()>,
}
impl EditorStreams {
    pub async fn dispatch(
        &mut self,
        manager: Arc<orch_core::SessionManager>,
        request: EditorRequest,
        output: mpsc::Sender<EditorEvent>,
    ) {
        self.streams.retain(|_, (_, _, sender)| !sender.is_closed());
        while self.tasks.try_join_next().is_some() {}
        let id = request.stream_id;
        if matches!(request.operation, EditorOperation::Shutdown) {
            let _ = manager
                .editor_close(request.actor_id, request.session_id)
                .await;
            self.streams.retain(|_, (actor, session, _)| {
                *actor != request.actor_id || *session != request.session_id
            });
            return;
        }
        if matches!(request.operation, EditorOperation::Open)
            && !self.streams.contains_key(&id)
            && self.streams.len() < 128
        {
            let (sender, receiver) = mpsc::channel(16);
            self.streams
                .insert(id, (request.actor_id, request.session_id, sender));
            self.tasks.spawn(async move {
                let _ = relay(manager, &request, &output, receiver).await;
                let _ = output
                    .send(EditorEvent {
                        stream_id: id,
                        session_id: request.session_id,
                        operation: EditorOperation::Close,
                    })
                    .await;
            });
        } else if let Some((actor, session, sender)) = self.streams.get(&id) {
            if *actor == request.actor_id
                && *session == request.session_id
                && sender.try_send(request.operation).is_ok()
            {
                return;
            }
            self.streams.remove(&id);
        } else {
            let _ = output
                .send(EditorEvent {
                    stream_id: id,
                    session_id: request.session_id,
                    operation: EditorOperation::Close,
                })
                .await;
        }
    }
}
async fn relay(
    manager: Arc<orch_core::SessionManager>,
    request: &EditorRequest,
    output: &mpsc::Sender<EditorEvent>,
    mut input: mpsc::Receiver<EditorOperation>,
) -> Result<(), ()> {
    let mut socket = manager
        .editor_connect(request.actor_id, request.session_id)
        .await
        .map_err(|_| ())?;
    let event = |operation| EditorEvent {
        stream_id: request.stream_id,
        session_id: request.session_id,
        operation,
    };
    output
        .send(event(EditorOperation::Open))
        .await
        .map_err(|_| ())?;
    let mut buffer = vec![0; 32768];
    loop {
        tokio::select! {
            bytes = socket.read(&mut buffer) => {
                let count = bytes.map_err(|_| ())?;
                if count == 0 {return Ok(());}
                tokio::time::timeout(Duration::from_secs(15),output.send(event(EditorOperation::Data{bytes:buffer[..count].to_vec()}))).await.map_err(|_| ())?.map_err(|_| ())?;
            }
            operation = input.recv() => match operation {
                Some(EditorOperation::Data{bytes}) => {tokio::time::timeout(Duration::from_secs(15), socket.write_all(&bytes)).await.map_err(|_| ())?.map_err(|_| ())?;}
                _ => return Ok(()),
            },
        }
    }
}
