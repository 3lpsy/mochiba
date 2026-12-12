use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
};
use gatehouse_wire::ProfileId;
use mochiba_extractors::Actor;
use mochiba_removal::ConfigRemoval as _;
use mochiba_sessions::{RevocationTrigger, SessionRevocation as _};
use mochiba_state::{Gatehouse, ServerError};
use serde::Deserialize;

/// `?expected_revision=N` on a declarative delete: the revision the caller last read.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpectedRevision {
    pub expected_revision: u64,
}

pub async fn delete_provider(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Query(query): Query<ExpectedRevision>,
) -> Result<StatusCode, ServerError> {
    server
        .delete_provider(&actor, &id, query.expected_revision)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn delete_provider_account(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Query(query): Query<ExpectedRevision>,
) -> Result<StatusCode, ServerError> {
    server
        .delete_provider_account(&actor, &id, query.expected_revision)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn delete_profile(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<ProfileId>,
    Query(query): Query<ExpectedRevision>,
) -> Result<StatusCode, ServerError> {
    server
        .delete_profile(&actor, id, query.expected_revision)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn delete_credential(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Query(query): Query<ExpectedRevision>,
) -> Result<StatusCode, ServerError> {
    server
        .delete_credential(&actor, &id, query.expected_revision)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn delete_team(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Query(query): Query<ExpectedRevision>,
) -> Result<StatusCode, ServerError> {
    server
        .delete_team(&actor, &id, query.expected_revision)
        .await?;
    // Grants naming the team stay in place but no longer admit its former members.
    server
        .supervise_revocation(&actor, RevocationTrigger::TeamChanged { team_id: &id })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
