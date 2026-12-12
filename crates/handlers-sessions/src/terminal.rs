use axum::{
    Json,
    extract::{Path, Query, State},
};
use gatehouse_wire::{RequestId, TerminalOperation, TerminalRequest};
use mochiba_extractors::Actor;
use mochiba_state::{Gatehouse, ServerError};
use mochiba_terminal::TerminalService;
use serde::Deserialize;
use serde_json::{Value, json};
use terminal_history::TerminalPage;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Open {
    terminal_id: RequestId,
    columns: u16,
    rows: u16,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    request_id: RequestId,
    bytes: Vec<u8>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resize {
    request_id: RequestId,
    columns: u16,
    rows: u16,
}

#[derive(Deserialize)]
pub struct Cursor {
    #[serde(default)]
    after: u64,
}

pub async fn open(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(session): Path<String>,
    Json(body): Json<Open>,
) -> Result<Json<Value>, ServerError> {
    execute(
        &server,
        &actor,
        &session,
        body.terminal_id,
        body.terminal_id,
        TerminalOperation::Open {
            columns: body.columns,
            rows: body.rows,
        },
    )
    .await
}

pub async fn input(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path((session, terminal)): Path<(String, RequestId)>,
    Json(body): Json<Input>,
) -> Result<Json<Value>, ServerError> {
    execute(
        &server,
        &actor,
        &session,
        terminal,
        body.request_id,
        TerminalOperation::Input { bytes: body.bytes },
    )
    .await
}

pub async fn resize(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path((session, terminal)): Path<(String, RequestId)>,
    Json(body): Json<Resize>,
) -> Result<Json<Value>, ServerError> {
    execute(
        &server,
        &actor,
        &session,
        terminal,
        body.request_id,
        TerminalOperation::Resize {
            columns: body.columns,
            rows: body.rows,
        },
    )
    .await
}

pub async fn close(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path((session, terminal)): Path<(String, RequestId)>,
) -> Result<Json<Value>, ServerError> {
    execute(
        &server,
        &actor,
        &session,
        terminal,
        RequestId::new(),
        TerminalOperation::Close,
    )
    .await
}

pub async fn output(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path((session, terminal)): Path<(String, RequestId)>,
    Query(cursor): Query<Cursor>,
) -> Result<Json<TerminalPage>, ServerError> {
    Ok(Json(
        server
            .terminal_output(&actor, &session, terminal, cursor.after)
            .await?,
    ))
}

async fn execute(
    server: &Gatehouse,
    principal: &mochiba_state::Principal,
    session: &str,
    terminal_id: RequestId,
    request_id: RequestId,
    operation: TerminalOperation,
) -> Result<Json<Value>, ServerError> {
    server
        .terminal_command(
            principal,
            TerminalRequest {
                session_id: session.parse().map_err(|_| ServerError::Invalid)?,
                terminal_id,
                request_id,
                actor_id: principal.actor_id,
                operation,
            },
        )
        .await?;
    Ok(Json(json!({"accepted":true})))
}

pub async fn list(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(session): Path<String>,
) -> Result<Json<Vec<RequestId>>, ServerError> {
    Ok(Json(server.list_terminals(&actor, &session).await?))
}
