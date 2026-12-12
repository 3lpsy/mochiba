use std::time::Duration;

use gatehouse_wire::{
    CommandEnvelope, CommandId, CrossSessionPermission, FilesystemOperation, FilesystemRequest,
    FollowupRequest, HarnessCommand, RequestId, SessionAction, SessionId, TurnId,
};
use mochiba_agent_tools_store::AgentToolContext;
use mochiba_filesystem::FilesystemRequests as _;
use mochiba_followups::FollowupQueue as _;
use mochiba_session_commands::SessionCommands as _;
use mochiba_state::{Gatehouse, service::now};
use orch_control::FilesystemOutcome;
use serde::Deserialize;
use serde_json::{Value, json};

use super::dispatch::{ToolCallError, ToolCallOutput};
use super::sessions::authorize_target;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadFilesArgs {
    session_id: SessionId,
    operation: String,
    #[serde(default)]
    path: String,
    #[serde(default)]
    offset: u64,
    #[serde(default)]
    limit: Option<u32>,
}

pub(super) async fn read_session_files(
    server: &Gatehouse,
    ctx: &AgentToolContext,
    arguments: Value,
) -> Result<ToolCallOutput, ToolCallError> {
    let args: ReadFilesArgs = serde_json::from_value(arguments).map_err(|_| {
        ToolCallError::failed("invalid_argument", "invalid read_session_files arguments")
    })?;
    let audit_path = Some(args.path.clone());
    let target = authorize_target(
        server,
        ctx,
        args.session_id,
        CrossSessionPermission::ReadFiles,
        SessionAction::BrowseFiles,
    )
    .await
    .map_err(|e| e.with_target(Some(args.session_id), audit_path.clone()))?;

    let operation = match args.operation.as_str() {
        "list" => FilesystemOperation::List {
            after: None,
            limit: u16::try_from(args.limit.unwrap_or(100))
                .unwrap_or(100)
                .clamp(1, 256),
        },
        "stat" => FilesystemOperation::Stat,
        "read" => FilesystemOperation::Read {
            offset: args.offset,
            length: args.limit.unwrap_or(32_768).clamp(1, 56_000),
        },
        _ => {
            return Err(ToolCallError::denied(
                "read_only_violation",
                "only list, stat, and read operations are permitted",
            )
            .with_target(Some(target.id), audit_path));
        }
    };
    let request_id = RequestId::new();
    let request = FilesystemRequest {
        request_id,
        session_id: target.id,
        actor_id: ctx.actor_id,
        root_id: "workspace".into(),
        path: args.path,
        operation,
    };
    let mut record = server
        .request_filesystem(&ctx.owner_principal, request)
        .await
        .map_err(|e| {
            ToolCallError::from_server(e).with_target(Some(target.id), audit_path.clone())
        })?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while record.outcome.is_none() {
        let now_instant = tokio::time::Instant::now();
        if now_instant >= deadline {
            return Err(
                ToolCallError::failed("timeout", "filesystem request timed out")
                    .with_target(Some(target.id), audit_path),
            );
        }
        let remaining = (deadline - now_instant).min(Duration::from_secs(1));
        let notified = server.changed.notified();
        let _ = tokio::time::timeout(remaining, notified).await;
        record = server
            .filesystem_result(
                &ctx.owner_principal,
                &target.id.to_string(),
                &request_id.to_string(),
            )
            .await
            .map_err(|e| {
                ToolCallError::from_server(e).with_target(Some(target.id), audit_path.clone())
            })?;
    }
    match record.outcome {
        Some(FilesystemOutcome::Success { response }) => Ok(ToolCallOutput {
            content: serde_json::to_value(response)
                .map_err(|_| ToolCallError::failed("unavailable", "could not encode response"))?,
            target_session_id: Some(target.id),
            target_template_id: None,
            target_path: audit_path,
        }),
        Some(FilesystemOutcome::Failed { reason }) => Err(ToolCallError::failed(
            "filesystem_error",
            format!("filesystem operation failed: {reason:?}"),
        )
        .with_target(Some(target.id), audit_path)),
        None => Err(
            ToolCallError::failed("timeout", "filesystem request did not complete")
                .with_target(Some(target.id), audit_path),
        ),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SendMessageArgs {
    session_id: SessionId,
    text: String,
    #[serde(default = "default_delivery")]
    delivery: String,
}

fn default_delivery() -> String {
    "send".into()
}

#[allow(clippy::too_many_lines)]
pub(super) async fn send_session_message(
    server: &Gatehouse,
    ctx: &AgentToolContext,
    arguments: Value,
) -> Result<ToolCallOutput, ToolCallError> {
    let args: SendMessageArgs = serde_json::from_value(arguments).map_err(|_| {
        ToolCallError::failed("invalid_argument", "invalid send_session_message arguments")
    })?;
    if args.session_id == ctx.session_id {
        return Err(ToolCallError::denied(
            "self_message_forbidden",
            "cannot send a cross-session message to self",
        )
        .with_target(Some(args.session_id), None));
    }
    if args.text.trim().is_empty() || args.text.len() > 32_768 || args.text.contains('\0') {
        return Err(ToolCallError::failed(
            "invalid_argument",
            "message text is empty or too large",
        )
        .with_target(Some(args.session_id), None));
    }
    let target = authorize_target(
        server,
        ctx,
        args.session_id,
        CrossSessionPermission::SendMessage,
        SessionAction::SendInput,
    )
    .await?;
    let tagged = format!(
        "[agent_tool origin=session:{}]\n{}",
        ctx.session_id, args.text
    );
    match args.delivery.as_str() {
        "send" | "steer" => {
            let command_id = CommandId::new();
            let turn_id = TurnId::new();
            let command = if args.delivery == "steer" {
                HarnessCommand::SteerMessage {
                    turn_id,
                    text: tagged,
                }
            } else {
                HarnessCommand::SendMessage {
                    turn_id,
                    text: tagged,
                }
            };
            server
                .command(
                    &ctx.owner_principal,
                    CommandEnvelope {
                        session_id: target.id,
                        actor_id: ctx.actor_id,
                        command_id,
                        command,
                    },
                )
                .await
                .map_err(|e| ToolCallError::from_server(e).with_target(Some(target.id), None))?;
            Ok(ToolCallOutput {
                content: json!({
                    "session_id": target.id,
                    "delivery": args.delivery,
                    "command_id": command_id,
                    "turn_id": turn_id,
                    "accepted": true,
                }),
                target_session_id: Some(target.id),
                target_template_id: None,
                target_path: None,
            })
        }
        "followup" => {
            let queued = server
                .enqueue_followup(
                    &ctx.owner_principal,
                    target.id,
                    FollowupRequest {
                        id: CommandId::new(),
                        text: tagged,
                        due_at: now(),
                        repeat_seconds: None,
                    },
                )
                .await
                .map_err(|e| ToolCallError::from_server(e).with_target(Some(target.id), None))?;
            Ok(ToolCallOutput {
                content: json!({
                    "session_id": target.id,
                    "delivery": "followup",
                    "command_id": queued.command_id,
                    "turn_id": queued.turn_id,
                    "accepted": true,
                }),
                target_session_id: Some(target.id),
                target_template_id: None,
                target_path: None,
            })
        }
        _ => Err(ToolCallError::failed(
            "invalid_argument",
            "delivery must be send, steer, or followup",
        )
        .with_target(Some(target.id), None)),
    }
}
