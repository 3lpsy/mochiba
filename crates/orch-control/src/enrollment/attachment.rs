use crate::IdentityConnector;
use gatehouse_wire::{RequestId, SessionId};
use orch_core::{CoreError, SessionAttachmentChunk, SessionAttachmentSource};
use std::sync::Arc;

pub struct RemoteSessionAttachments {
    connector: Arc<IdentityConnector>,
}

impl RemoteSessionAttachments {
    pub fn new(connector: Arc<IdentityConnector>) -> Self {
        Self { connector }
    }
}

#[async_trait::async_trait]
impl SessionAttachmentSource for RemoteSessionAttachments {
    async fn fetch_chunk(
        &self,
        session_id: SessionId,
        attachment_id: RequestId,
        offset: u64,
    ) -> Result<SessionAttachmentChunk, CoreError> {
        self.connector
            .fetch_session_attachment_chunk(session_id, attachment_id, offset)
            .await
            .map_err(|error| match error {
                crate::ControlError::Unauthorized => {
                    CoreError::Unauthorized("session attachment access denied")
                }
                _ => CoreError::Filesystem(orch_filesystem::FilesystemError::Unavailable),
            })
    }
}
