use mochiba_state::Gatehouse;
use mochiba_workspaces::WorkspaceArtifactsDownload as _;
use orch_control::{WorkspaceArtifactRequest, WorkspaceArtifactResponse};
use tonic::{Request, Response, Status, codegen::BoxFuture};

pub(super) struct Download(pub Gatehouse);
impl tonic::server::UnaryService<WorkspaceArtifactRequest> for Download {
    type Response = WorkspaceArtifactResponse;
    type Future = BoxFuture<Response<Self::Response>, Status>;
    fn call(&mut self, request: Request<WorkspaceArtifactRequest>) -> Self::Future {
        let server = self.0.clone();
        Box::pin(async move {
            let identity = super::identity::peer(&server, &request)?;
            super::identity::current(&server, &identity)
                .await
                .map_err(super::transport::status)?;
            let request = request.into_inner();
            if request.descriptor_json.len() > 16_384 {
                return Err(Status::invalid_argument("invalid artifact descriptor"));
            }
            let descriptor = serde_json::from_slice(&request.descriptor_json)
                .map_err(|_| Status::invalid_argument("invalid artifact descriptor"))?;
            let chunk = server
                .workspace_artifact_chunk(
                    &identity.binding.orchestrator_id.to_string(),
                    &descriptor,
                    request.offset,
                )
                .await
                .map_err(super::transport::status)?;
            Ok(Response::new(WorkspaceArtifactResponse {
                chunk,
                offset: request.offset,
            }))
        })
    }
}
