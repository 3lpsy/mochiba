use axum::{
    Json,
    extract::{Query, State},
};
use gatehouse_vault::{Access, CredentialAuditQuery};
use gatehouse_wire::{ActorId, CredentialAuditPage, CredentialAuditTargetKind};
use mochiba_extractors::Actor;
use mochiba_state::{Gatehouse, ServerError};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuditQuery {
    #[serde(default)]
    before: Option<String>,
    #[serde(default)]
    limit: Option<u64>,
    #[serde(default)]
    target_kind: Option<CredentialAuditTargetKind>,
    #[serde(default)]
    target_id: Option<String>,
    #[serde(default)]
    actor_user_id: Option<ActorId>,
}

pub async fn list(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Query(query): Query<AuditQuery>,
) -> Result<Json<CredentialAuditPage>, ServerError> {
    actor.ensure_admin()?;
    let page = server
        .vault()?
        .list_audit(
            Access {
                actor_id: actor.actor_id,
                is_admin: actor.is_admin,
            },
            CredentialAuditQuery {
                before: query.before,
                limit: query.limit,
                target_kind: query.target_kind,
                target_id: query.target_id,
                actor_user_id: query.actor_user_id,
            },
        )
        .await?;
    Ok(Json(page))
}
