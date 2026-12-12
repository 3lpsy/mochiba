use gatehouse_wire::{CrossSessionPermission, SessionAction, SessionId};
use mochiba_agent_tools_store::{AgentToolContext, CrossSessionGrants as _};
use mochiba_conversations::read_bounded_transcript;
use mochiba_state::{Gatehouse, SessionRecord};
use serde::Deserialize;
use serde_json::{Value, json};

use super::dispatch::{MAX_TOOL_RESULT_BYTES, ToolCallError, ToolCallOutput};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListSessionsArgs {
    #[serde(default)]
    include_stopped: bool,
    #[serde(default)]
    limit: Option<usize>,
}

pub(super) async fn list_sessions(
    server: &Gatehouse,
    ctx: &AgentToolContext,
    arguments: Value,
) -> Result<ToolCallOutput, ToolCallError> {
    let args: ListSessionsArgs = if arguments.is_null() {
        ListSessionsArgs {
            include_stopped: false,
            limit: None,
        }
    } else {
        serde_json::from_value(arguments)
            .map_err(|_| ToolCallError::failed("invalid_argument", "invalid list arguments"))?
    };
    let limit = args.limit.unwrap_or(50).clamp(1, 100);
    let (_, caller): (_, SessionRecord) = server
        .document("sessions", &ctx.session_id.to_string())
        .await
        .map_err(ToolCallError::from_server)?;
    let mut items = Vec::new();
    let mut after = None;
    loop {
        let page = server
            .store
            .list_page("sessions", after.as_deref(), 200)
            .await
            .map_err(|e| ToolCallError::from_server(e.into()))?;
        for doc in page.documents {
            let record: SessionRecord = serde_json::from_value(doc.value)
                .map_err(|_| ToolCallError::failed("unavailable", "corrupt session record"))?;
            if record.owner_id != ctx.actor_id {
                continue;
            }
            if !args.include_stopped
                && matches!(
                    record.status.as_str(),
                    "completed" | "failed" | "stopped" | "reconciliation_required"
                )
            {
                continue;
            }
            let allowed = is_any_cross_session_allowed(server, ctx, &caller, &record).await?;
            if !allowed {
                continue;
            }
            items.push(json!({
                "session_id": record.id,
                "profile_id": record.start.request.profile_id,
                "machine_id": record.machine_id,
                "harness": record.start.request.harness,
                "status": record.status,
                "parent_session_id": record.parent_session_id,
                "spawn_depth": record.spawn_depth,
                "is_self": record.id == ctx.session_id,
            }));
            if items.len() >= limit {
                break;
            }
        }
        if items.len() >= limit || page.next.is_none() {
            break;
        }
        after = page.next;
    }
    Ok(ToolCallOutput {
        content: json!({ "sessions": items }),
        target_session_id: None,
        target_template_id: None,
        target_path: None,
    })
}

async fn is_any_cross_session_allowed(
    server: &Gatehouse,
    ctx: &AgentToolContext,
    caller: &SessionRecord,
    target: &SessionRecord,
) -> Result<bool, ToolCallError> {
    for perm in [
        CrossSessionPermission::ReadTranscript,
        CrossSessionPermission::ReadFiles,
        CrossSessionPermission::SendMessage,
    ] {
        if server
            .is_cross_session_authorized(
                &ctx.owner_principal,
                caller,
                target,
                &ctx.effective_policy,
                perm,
            )
            .await
            .map_err(ToolCallError::from_server)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadSessionArgs {
    session_id: SessionId,
    #[serde(default)]
    after_sequence: u64,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    include_tools: bool,
}

pub(super) async fn read_session(
    server: &Gatehouse,
    ctx: &AgentToolContext,
    arguments: Value,
) -> Result<ToolCallOutput, ToolCallError> {
    let args: ReadSessionArgs = serde_json::from_value(arguments)
        .map_err(|_| ToolCallError::failed("invalid_argument", "invalid read_session arguments"))?;
    let target = authorize_target(
        server,
        ctx,
        args.session_id,
        CrossSessionPermission::ReadTranscript,
        SessionAction::Observe,
    )
    .await?;
    let transcript = read_bounded_transcript(
        server,
        &ctx.owner_principal,
        target.id,
        args.after_sequence,
        args.limit.unwrap_or(50),
        args.include_tools,
        MAX_TOOL_RESULT_BYTES.saturating_sub(4_096),
    )
    .await
    .map_err(|e| ToolCallError::from_server(e).with_target(Some(target.id), None))?;
    Ok(ToolCallOutput {
        content: json!({
            "session_id": target.id,
            "status": target.status,
            "entries": transcript.entries,
            "next_sequence": transcript.next_sequence,
            "truncated": transcript.truncated,
        }),
        target_session_id: Some(target.id),
        target_template_id: None,
        target_path: None,
    })
}

pub(super) async fn authorize_target(
    server: &Gatehouse,
    ctx: &AgentToolContext,
    target_id: SessionId,
    permission: CrossSessionPermission,
    action: SessionAction,
) -> Result<SessionRecord, ToolCallError> {
    let (_, caller): (_, SessionRecord) = server
        .document("sessions", &ctx.session_id.to_string())
        .await
        .map_err(ToolCallError::from_server)?;
    let (_, target): (_, SessionRecord) = server
        .document("sessions", &target_id.to_string())
        .await
        .map_err(|e| ToolCallError::from_server(e).with_target(Some(target_id), None))?;
    let authorized = server
        .is_cross_session_authorized(
            &ctx.owner_principal,
            &caller,
            &target,
            &ctx.effective_policy,
            permission,
        )
        .await
        .map_err(|e| ToolCallError::from_server(e).with_target(Some(target_id), None))?;
    if !authorized || !target.start.request.allowed_actions.contains(&action) {
        return Err(ToolCallError::denied(
            "cross_session_denied",
            "target session access denied by policy",
        )
        .with_target(Some(target_id), None));
    }
    Ok(target)
}
