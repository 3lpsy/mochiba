use gatehouse_wire::{EnsureValid, MAX_FILESYSTEM_CHUNK_BYTES, RequestId, SessionId};
use mochiba_session_attachments::SessionAttachments as _;
use mochiba_state::Gatehouse;
use orch_control::{SessionAttachmentRequest, SessionAttachmentResponse};
use tonic::{Request, Response, Status, codegen::BoxFuture};

pub(super) struct Download(pub Gatehouse);

impl tonic::server::UnaryService<SessionAttachmentRequest> for Download {
    type Response = SessionAttachmentResponse;
    type Future = BoxFuture<Response<Self::Response>, Status>;

    fn call(&mut self, request: Request<SessionAttachmentRequest>) -> Self::Future {
        let server = self.0.clone();
        Box::pin(async move {
            let identity = super::identity::peer(&server, &request)?;
            super::identity::current(&server, &identity)
                .await
                .map_err(super::transport::status)?;
            let req = request.into_inner();
            let session_id: SessionId = req
                .session_id
                .parse()
                .map_err(|_| Status::invalid_argument("invalid session_id"))?;
            let attachment_id: RequestId = req
                .attachment_id
                .parse()
                .map_err(|_| Status::invalid_argument("invalid attachment_id"))?;
            session_id
                .ensure_valid()
                .map_err(|_| Status::invalid_argument("invalid session_id"))?;
            attachment_id
                .ensure_valid()
                .map_err(|_| Status::invalid_argument("invalid attachment_id"))?;
            let (chunk, total_size) = server
                .read_attachment_chunk_for_machine(
                    &identity.binding.orchestrator_id.to_string(),
                    session_id,
                    attachment_id,
                    req.offset,
                    MAX_FILESYSTEM_CHUNK_BYTES as usize,
                )
                .await
                .map_err(super::transport::status)?;
            Ok(Response::new(SessionAttachmentResponse {
                chunk,
                offset: req.offset,
                total_size,
            }))
        })
    }
}
