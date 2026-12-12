use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
};
use gatehouse_wire::{
    CreatePreviewRequest, PreviewTunnel, PreviewTunnelList, RequestId, SessionId,
};
use mochiba_extractors::Actor;
use mochiba_preview::PreviewStreams as _;
use mochiba_state::{Gatehouse, ServerError};

pub async fn create(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    headers: HeaderMap,
    Path(id): Path<SessionId>,
    Json(request): Json<CreatePreviewRequest>,
) -> Result<Json<PreviewTunnel>, ServerError> {
    let parent = mochiba_extractors::credential(&headers)?;
    Ok(Json(
        server.create_preview(&actor, parent, id, request).await?,
    ))
}

pub async fn list(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<SessionId>,
) -> Result<Json<PreviewTunnelList>, ServerError> {
    Ok(Json(server.list_previews(&actor, id).await?))
}

pub async fn revoke(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path((id, preview_id)): Path<(SessionId, RequestId)>,
) -> Result<StatusCode, ServerError> {
    server.revoke_preview(&actor, id, preview_id).await?;
    Ok(StatusCode::NO_CONTENT)
}
