use gatehouse_wire::{CachedSkill, EnsureValid, MAX_ASSET_BYTES, RemoteAssetBlobQuery};
use mochiba_state::{Gatehouse, SessionRecord, service::digest};
use orch_control::{RemoteAssetBlobRequest, RemoteAssetBlobResponse};
use tonic::{Request, Response, Status, codegen::BoxFuture};

const MAX_QUERY_JSON_BYTES: usize = 16_384;

pub(super) struct Download(pub Gatehouse);

impl tonic::server::UnaryService<RemoteAssetBlobRequest> for Download {
    type Response = RemoteAssetBlobResponse;
    type Future = BoxFuture<Response<Self::Response>, Status>;

    fn call(&mut self, request: Request<RemoteAssetBlobRequest>) -> Self::Future {
        let server = self.0.clone();
        Box::pin(async move {
            let identity = super::identity::peer(&server, &request)?;
            super::identity::current(&server, &identity)
                .await
                .map_err(super::transport::status)?;
            let request = request.into_inner();
            if request.query_json.len() > MAX_QUERY_JSON_BYTES {
                return Err(Status::invalid_argument("invalid remote asset query"));
            }
            let query: RemoteAssetBlobQuery = serde_json::from_slice(&request.query_json)
                .map_err(|_| Status::invalid_argument("invalid remote asset query"))?;
            query
                .ensure_valid()
                .map_err(|_| Status::invalid_argument("invalid remote asset query"))?;
            let peer_machine = identity.binding.orchestrator_id.to_string();
            let session_doc = server
                .store
                .get("sessions", &query.session_id.to_string())
                .await
                .map_err(|error| super::transport::status(error.into()))?
                .ok_or_else(|| Status::permission_denied("access denied"))?;
            let session: SessionRecord = serde_json::from_value(session_doc.value)
                .map_err(|_| Status::unavailable("service unavailable"))?;
            let is_assigned = session.machine_id == peer_machine
                && !session.revocation_pending
                && matches!(
                    session.status.as_str(),
                    "pending" | "starting" | "ready" | "running" | "waiting_for_approval"
                )
                && session.remote_assets.iter().any(|descriptor| {
                    descriptor.source_id == query.source_id
                        && descriptor.revision == query.revision
                        && descriptor.locator == query.locator
                        && descriptor.sha256.eq_ignore_ascii_case(&query.sha256)
                });
            if !is_assigned {
                return Err(Status::permission_denied("access denied"));
            }
            // Enforce live Vault authorization server-side without ever releasing raw secret bytes.
            for cred_req in session
                .remote_asset_credential_requests
                .iter()
                .filter(|req| req.recipient == query.source_id)
            {
                let vault = server.vault().map_err(super::transport::status)?;
                vault
                    .authorize_asset_delivery(
                        session.owner_id,
                        session.id,
                        &peer_machine,
                        session.start.request.profile_id,
                        session.start.request.harness,
                        &cred_req.credential_id,
                        &query.source_id,
                    )
                    .await
                    .map_err(|error| super::transport::status(error.into()))?;
            }
            let content = load_verified_blob(&server, &query)
                .await
                .map_err(super::transport::status)?;
            Ok(Response::new(RemoteAssetBlobResponse { content }))
        })
    }
}

async fn load_verified_blob(
    server: &Gatehouse,
    query: &RemoteAssetBlobQuery,
) -> Result<Vec<u8>, mochiba_state::ServerError> {
    let bytes = if let Some(bytes) =
        mochiba_skills::blobs::load_blob(&server.store, &query.sha256).await?
    {
        bytes
    } else {
        let (_, skill): (_, CachedSkill) = server.document("skills", &query.source_id).await?;
        mochiba_skills::blobs::load_skill_blob(&server.store, &skill, &query.locator, &query.sha256)
            .await?
            .ok_or(mochiba_state::ServerError::Unavailable)?
    };
    if bytes.len() > MAX_ASSET_BYTES || !digest(&bytes).eq_ignore_ascii_case(&query.sha256) {
        return Err(mochiba_state::ServerError::Unavailable);
    }
    Ok(bytes)
}
