use super::client::status_error;
use crate::{
    CheckpointFrames, ClientMessage, ControlConnection, ControlError, Frame,
    MAX_INLINE_CHECKPOINT_BYTES, ServerMessage, checkpoint_frames,
};
use async_trait::async_trait;
use gatehouse_wire::FilesystemOperation;
use tokio::sync::mpsc;
use tonic::Streaming;

pub(super) struct Connection {
    pub(super) outgoing: mpsc::Sender<Frame>,
    pub(super) incoming: Streaming<Frame>,
    pub(super) download: Option<CheckpointFrames<ServerMessage>>,
}

#[async_trait]
impl ControlConnection for Connection {
    async fn send(&mut self, message: ClientMessage) -> Result<(), ControlError> {
        message.ensure_valid()?;
        match message {
            ClientMessage::TurnCheckpoint {
                sequence,
                envelope,
                workspace,
            } if workspace.encoded_bytes().len() > MAX_INLINE_CHECKPOINT_BYTES => {
                let header = ClientMessage::Event { sequence, envelope };
                for frame in checkpoint_frames(&header, &workspace.manifest(), &workspace)? {
                    self.send_frame(frame).await?;
                }
                Ok(())
            }
            other => self.send_frame(Frame::message(&other)?).await,
        }
    }

    async fn receive(&mut self) -> Result<Option<ServerMessage>, ControlError> {
        loop {
            let Some(frame) = self
                .incoming
                .message()
                .await
                .map_err(|status| status_error(&status))?
            else {
                return if self.download.is_some() {
                    Err(ControlError::Unavailable)
                } else {
                    Ok(None)
                };
            };
            if let Some(download) = self.download.as_mut() {
                if !download.push(&frame)? {
                    continue;
                }
                let (mut header, workspace) = self
                    .download
                    .take()
                    .ok_or(ControlError::Invalid)?
                    .finish()?;
                let ServerMessage::Filesystem { request, .. } = &mut header else {
                    return Err(ControlError::Invalid);
                };
                request.operation = FilesystemOperation::RestoreWorkspace { workspace };
                return Ok(Some(header));
            }
            if !frame.checkpoint_header.is_empty() {
                let (download, manifest) = CheckpointFrames::<ServerMessage>::start(&frame)?;
                download.header.ensure_valid()?;
                if !matches!(&download.header, ServerMessage::Filesystem { request, .. }
                    if matches!(&request.operation, FilesystemOperation::RestoreWorkspaceArchive { manifest: expected } if expected == &manifest))
                {
                    return Err(ControlError::Invalid);
                }
                self.download = Some(download);
                continue;
            }
            let message: ServerMessage = frame.decode()?;
            message.ensure_valid()?;
            return Ok(Some(message));
        }
    }
}

impl Connection {
    async fn send_frame(&self, frame: Frame) -> Result<(), ControlError> {
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            self.outgoing.send(frame),
        )
        .await
        .map_err(|_| ControlError::Unavailable)?
        .map_err(|_| ControlError::Unavailable)
    }
}
