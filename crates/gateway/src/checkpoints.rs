use super::stream::{StreamIdentity, decode, send, send_frame};
use gatehouse_wire::{FilesystemOperation, HarnessEvent};
use mochiba_conversations::{
    ConversationCheckpointsArchive as _, ConversationCheckpointsDelivery as _,
};
use mochiba_guards::MachineAccess as _;
use mochiba_state::{Gatehouse, Machine, ServerError, SessionRecord, now};
use orch_control::{
    CheckpointFrames, ClientMessage, Frame, MAX_INLINE_CHECKPOINT_BYTES, ServerMessage,
    checkpoint_frames,
};
use std::time::{Duration, Instant};
use tokio::sync::{OwnedSemaphorePermit, mpsc};
use tonic::Status;

pub struct Received {
    pub message: ClientMessage,
    _permit: Option<OwnedSemaphorePermit>,
}

pub struct Upload {
    frames: CheckpointFrames<ClientMessage>,
    started: Instant,
    permit: OwnedSemaphorePermit,
}

impl Upload {
    pub(super) fn is_expired(&self) -> bool {
        self.started.elapsed() > Duration::from_secs(60)
    }
}

pub trait CheckpointStream {
    fn receive_checkpoint_frame(
        &self,
        identity: &StreamIdentity,
        frame: &Frame,
        upload: &mut Option<Upload>,
    ) -> impl Future<Output = Result<Option<Received>, ServerError>> + Send;
    fn send_checkpoint_assignment(
        &self,
        output: &mpsc::Sender<Result<Frame, Status>>,
        identity: &StreamIdentity,
        assignment: ServerMessage,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl CheckpointStream for Gatehouse {
    async fn receive_checkpoint_frame(
        &self,
        identity: &StreamIdentity,
        frame: &Frame,
        upload: &mut Option<Upload>,
    ) -> Result<Option<Received>, ServerError> {
        if let Some(current) = upload {
            if current.is_expired() {
                return Err(ServerError::Unavailable);
            }
            checkpoint_machine(self, identity).await?;
            if !current
                .frames
                .push(frame)
                .map_err(|_| ServerError::Invalid)?
            {
                return Ok(None);
            }
            let current = upload.take().ok_or(ServerError::Invalid)?;
            let (header, workspace) = current.frames.finish().map_err(|_| ServerError::Invalid)?;
            let ClientMessage::Event { sequence, envelope } = header else {
                return Err(ServerError::Invalid);
            };
            return Ok(Some(Received {
                message: ClientMessage::TurnCheckpoint {
                    sequence,
                    envelope,
                    workspace,
                },
                _permit: Some(current.permit),
            }));
        }
        if frame.checkpoint_header.is_empty() {
            let message = decode(frame)?;
            let permit = if let ClientMessage::TurnCheckpoint { workspace, .. } = &message {
                if workspace.encoded_bytes().len() > MAX_INLINE_CHECKPOINT_BYTES {
                    return Err(ServerError::Invalid);
                }
                Some(
                    self.checkpoint_slots
                        .clone()
                        .try_acquire_owned()
                        .map_err(|_| ServerError::Unavailable)?,
                )
            } else {
                None
            };
            return Ok(Some(Received {
                message,
                _permit: permit,
            }));
        }
        let (frames, _) =
            CheckpointFrames::<ClientMessage>::start(frame).map_err(|_| ServerError::Invalid)?;
        frames
            .header
            .ensure_valid()
            .map_err(|_| ServerError::Invalid)?;
        let ClientMessage::Event { sequence, envelope } = &frames.header else {
            return Err(ServerError::Invalid);
        };
        if !matches!(
            envelope.event,
            HarnessEvent::TurnCompleted { .. } | HarnessEvent::Ready { .. }
        ) {
            return Err(ServerError::Invalid);
        }
        let machine = checkpoint_machine(self, identity).await?;
        let (_, session): (_, SessionRecord) = self
            .document("sessions", &envelope.session_id.to_string())
            .await?;
        if session.machine_id != machine.id || *sequence > machine.received_events.saturating_add(1)
        {
            return Err(ServerError::Forbidden);
        }
        let permit = self
            .checkpoint_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| ServerError::Unavailable)?;
        *upload = Some(Upload {
            frames,
            started: Instant::now(),
            permit,
        });
        Ok(None)
    }

    async fn send_checkpoint_assignment(
        &self,
        output: &mpsc::Sender<Result<Frame, Status>>,
        identity: &StreamIdentity,
        assignment: ServerMessage,
    ) -> Result<(), ServerError> {
        let ServerMessage::Filesystem {
            request,
            expires_at_unix_seconds,
            ..
        } = &assignment
        else {
            return send(output, assignment).await;
        };
        let manifest = match &request.operation {
            FilesystemOperation::RestoreWorkspaceArchive { manifest } => manifest.clone(),
            FilesystemOperation::RestoreWorkspace { workspace } => workspace.manifest(),
            _ => return send(output, assignment).await,
        };
        let machine = checkpoint_machine(self, identity).await?;
        let permitted = self
            .ensure_restore_delivery(&machine, request, &manifest)
            .await;
        if *expires_at_unix_seconds <= now()
            || matches!(
                permitted,
                Err(ServerError::Forbidden | ServerError::NotFound | ServerError::Conflict)
            )
        {
            // A revoked assignment still needs a terminal receipt so subsequent assignments can run.
            let mut denied = assignment;
            if let ServerMessage::Filesystem { request, .. } = &mut denied {
                request.operation = FilesystemOperation::RestoreWorkspaceArchive { manifest };
            }
            return send(output, denied).await;
        }
        permitted?;
        if matches!(
            request.operation,
            FilesystemOperation::RestoreWorkspace { .. }
        ) {
            return send(output, assignment).await;
        }
        let _permit = self
            .checkpoint_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| ServerError::Unavailable)?;
        let workspace = match self.checkpoint_archive(&manifest.sha256).await {
            Ok(archive) => archive,
            Err(ServerError::NotFound | ServerError::Invalid) => {
                return send(output, assignment).await;
            }
            Err(error) => return Err(error),
        };
        if workspace.encoded_bytes().len() <= MAX_INLINE_CHECKPOINT_BYTES {
            let mut inline = assignment;
            if let ServerMessage::Filesystem { request, .. } = &mut inline {
                request.operation = FilesystemOperation::RestoreWorkspace { workspace };
            }
            return send(output, inline).await;
        }
        for frame in checkpoint_frames(&assignment, &manifest, &workspace)
            .map_err(|_| ServerError::Invalid)?
        {
            let machine = checkpoint_machine(self, identity).await?;
            if *expires_at_unix_seconds <= now() {
                return Err(ServerError::Forbidden);
            }
            self.ensure_restore_delivery(&machine, request, &manifest)
                .await?;
            send_frame(output, frame).await?;
        }
        Ok(())
    }
}

async fn checkpoint_machine(
    server: &Gatehouse,
    identity: &StreamIdentity,
) -> Result<Machine, ServerError> {
    if identity.certificate_expiry <= now() {
        return Err(ServerError::Forbidden);
    }
    let (_, machine): (_, Machine) = server.document("machines", &identity.id).await?;
    server
        .ensure_connection(&machine, identity.connection)
        .await?;
    Ok(machine)
}
