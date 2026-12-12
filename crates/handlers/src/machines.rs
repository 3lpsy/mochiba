use axum::{
    Json,
    extract::{Path, State},
};
use mochiba_enrollment::EnrollmentService;
use mochiba_enrollment::MintEnrollment;
use mochiba_extractors::Actor;
use mochiba_sessions::SessionAdmission;
use mochiba_state::{Gatehouse, ServerError};
use serde::Deserialize;
use serde_json::{Value, json};

pub async fn enrollment(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Json(request): Json<MintEnrollment>,
) -> Result<Json<Value>, ServerError> {
    Ok(Json(
        json!({"token":server.mint_enrollment(&actor,request).await?}),
    ))
}

pub async fn approve(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
) -> Result<Json<Value>, ServerError> {
    let response = server.approve_enrollment(&actor, &id).await?;
    Ok(Json(
        json!({"id":response.enrollment_id,"state":response.state}),
    ))
}

pub async fn revoke(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
) -> Result<Json<Value>, ServerError> {
    server.revoke_machine(&actor, &id).await?;
    Ok(Json(json!({"revoked":true})))
}

pub async fn start(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<gatehouse_wire::StartSessionEnvelope>,
) -> Result<Json<Value>, ServerError> {
    server.start_session(&actor, &id, request).await?;
    Ok(Json(json!({"accepted":true})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Launch {
    envelope: gatehouse_wire::StartSessionEnvelope,
    credentials: Vec<gatehouse_vault::LeaseRequest>,
    #[serde(default)]
    agent_tools_override: Option<gatehouse_wire::SessionAgentToolOverride>,
}

pub async fn start_credentials(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<Launch>,
) -> Result<Json<Value>, ServerError> {
    server
        .start_with_credentials_override(
            &actor,
            &id,
            request.envelope,
            request.credentials,
            request.agent_tools_override,
        )
        .await?;
    Ok(Json(json!({"accepted":true})))
}
