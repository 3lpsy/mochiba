use super::{
    identity::{current, peer},
    transport::status,
};
use gatehouse_wire::AuthRefreshMetadata;
use mochiba_state::Gatehouse;
use orch_control::{RefreshAuthRequest, RefreshAuthResponse};
use tonic::codegen::BoxFuture;
use tonic::{Request, Response, Status};

pub(super) struct RefreshAuth(pub Gatehouse);

impl tonic::server::UnaryService<RefreshAuthRequest> for RefreshAuth {
    type Response = RefreshAuthResponse;
    type Future = BoxFuture<Response<Self::Response>, Status>;

    fn call(&mut self, request: Request<RefreshAuthRequest>) -> Self::Future {
        let server = self.0.clone();
        Box::pin(async move {
            let identity = peer(&server, &request)?;
            current(&server, &identity).await.map_err(status)?;
            let mut body = request.into_inner();
            if body.metadata_json.len() > 4_096
                || body.auth_utf8.is_empty()
                || body.auth_utf8.len() > 65_536
                || body.auth_utf8.contains(&0)
            {
                return Err(Status::invalid_argument("invalid auth refresh payload"));
            }
            let metadata: AuthRefreshMetadata = serde_json::from_slice(&body.metadata_json)
                .map_err(|_| Status::invalid_argument("invalid auth refresh metadata"))?;
            let version = server
                .vault()
                .map_err(status)?
                .refresh_native_auth_bytes(
                    &identity.binding.orchestrator_id.to_string(),
                    &metadata,
                    std::mem::take(&mut body.auth_utf8),
                )
                .await
                .map_err(|error| status(error.into()))?;
            Ok(Response::new(RefreshAuthResponse { version }))
        })
    }
}
