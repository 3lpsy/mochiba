use mochiba_state::Gatehouse;
use mochiba_workspaces::WorkspaceCredentials as _;
use orch_control::{RedeemResponse, WorkspaceGitCredentialRequest};
use tonic::{Request, Response, Status, codegen::BoxFuture};

pub(super) struct Redeem(pub Gatehouse);
impl tonic::server::UnaryService<WorkspaceGitCredentialRequest> for Redeem {
    type Response = RedeemResponse;
    type Future = BoxFuture<Response<Self::Response>, Status>;
    fn call(&mut self, request: Request<WorkspaceGitCredentialRequest>) -> Self::Future {
        let server = self.0.clone();
        Box::pin(async move {
            let identity = super::identity::peer(&server, &request)?;
            super::identity::current(&server, &identity)
                .await
                .map_err(super::transport::status)?;
            let request = request.into_inner();
            if request.binding_json.len() > 16_384 {
                return Err(Status::invalid_argument("invalid workspace binding"));
            }
            let binding = serde_json::from_slice(&request.binding_json)
                .map_err(|_| Status::invalid_argument("invalid workspace binding"))?;
            let connection = request
                .connection_id
                .parse()
                .map_err(|_| Status::invalid_argument("invalid connection"))?;
            let secret = server
                .redeem_workspace_git(
                    &identity.binding.orchestrator_id.to_string(),
                    connection,
                    &binding,
                )
                .await
                .map_err(super::transport::status)?;
            if secret.expose_secret().len() > 65_000 {
                return Err(Status::failed_precondition(
                    "credential exceeds transfer limit",
                ));
            }
            Ok(Response::new(RedeemResponse {
                secret_utf8: secret.expose_secret().as_bytes().to_vec(),
            }))
        })
    }
}
