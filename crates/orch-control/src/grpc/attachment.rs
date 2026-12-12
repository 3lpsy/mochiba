use super::{GrpcConnector, client::client, messages};
use crate::ControlError;
use gatehouse_wire::{MAX_FILESYSTEM_CHUNK_BYTES, RequestId, SessionId};
use orch_core::SessionAttachmentChunk;
use tonic::{Request, transport::Channel};
use tonic_prost::ProstCodec;

impl GrpcConnector {
    pub(crate) async fn connect_attachment_channel(&self) -> Result<Channel, ControlError> {
        self.tls
            .endpoint()?
            .timeout(std::time::Duration::from_secs(30))
            .connect()
            .await
            .map_err(|_| ControlError::Unavailable)
    }

    pub(crate) async fn fetch_session_attachment_chunk_on_channel(
        channel: Channel,
        session_id: SessionId,
        attachment_id: RequestId,
        offset: u64,
    ) -> Result<SessionAttachmentChunk, ControlError> {
        let mut grpc =
            client(channel).max_decoding_message_size(MAX_FILESYSTEM_CHUNK_BYTES as usize + 64);
        grpc.ready().await.map_err(|_| ControlError::Unavailable)?;
        let response: tonic::Response<messages::SessionAttachmentResponse> =
            gatehouse_trace_context::operation_result(
                gatehouse_trace_context::Operation::GatewayCall,
                grpc.unary(
                    Request::new(messages::SessionAttachmentRequest {
                        session_id: session_id.to_string(),
                        attachment_id: attachment_id.to_string(),
                        offset,
                    }),
                    "/gatehouse.orchestrator.v1.OrchestratorGateway/SessionAttachment"
                        .parse()
                        .map_err(|_| ControlError::Invalid)?,
                    ProstCodec::default(),
                ),
            )
            .await
            .map_err(|status| super::client::status_error(&status))?;
        let inner = response.into_inner();
        Ok(SessionAttachmentChunk {
            chunk: inner.chunk,
            offset: inner.offset,
            total_size: inner.total_size,
        })
    }

    pub async fn fetch_session_attachment_chunk(
        &self,
        session_id: SessionId,
        attachment_id: RequestId,
        offset: u64,
    ) -> Result<SessionAttachmentChunk, ControlError> {
        let channel = self.connect_attachment_channel().await?;
        Self::fetch_session_attachment_chunk_on_channel(channel, session_id, attachment_id, offset)
            .await
    }
}
