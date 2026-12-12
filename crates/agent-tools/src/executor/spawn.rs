use std::collections::BTreeSet;
use std::path::Path;

use gatehouse_wire::{
    ApprovalPolicy, CommandId, HarnessKind, HarnessOptions, ProfileId, SessionAction, SessionId,
    SessionSpawnLineage, StartSessionEnvelope, StartSessionRequest, approval_policy_rank,
    strictest_approval_policy,
};
use mochiba_agent_tools_store::{
    AgentToolContext, AgentToolLineage as _, AgentToolPolicyService as _,
};
use mochiba_conversations::ConversationControlGuard as _;
use mochiba_sessions::SessionAdmission as _;
use mochiba_state::{Gatehouse, Profile, SessionRecord, service::ensure_name};
use serde::Deserialize;
use serde_json::{Value, json};

use super::dispatch::{ToolCallError, ToolCallOutput};
use super::spawn_helpers::{
    build_child_override, reserve_spawn_slot, resolve_child_approval_policy,
    stamp_child_session_metadata, validate_initial_prompt,
};
use super::spawn_launch::{dispatch_initial_prompt, resolve_child_credentials};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LaunchSessionArgs {
    pub profile_id: ProfileId,
    pub machine_id: String,
    pub harness: HarnessKind,
    pub workspace_path: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub approval_policy: Option<ApprovalPolicy>,
    #[serde(default)]
    pub initial_prompt: Option<String>,
}

pub(super) struct ChildLaunchParams {
    pub child_id: SessionId,
    pub machine_id: String,
    pub target_profile: Profile,
    pub harness: HarnessKind,
    pub workspace_path: String,
    pub model: Option<String>,
    pub account_id: Option<String>,
    pub approval_policy: Option<ApprovalPolicy>,
    pub initial_prompt: Option<String>,
}

pub(super) struct ChildStartOutcome {
    pub spawn_depth: u8,
    pub initial_prompt_dispatched: Option<bool>,
}

pub(super) async fn launch_session(
    server: &Gatehouse,
    ctx: &AgentToolContext,
    arguments: Value,
) -> Result<ToolCallOutput, ToolCallError> {
    let args: LaunchSessionArgs = serde_json::from_value(arguments).map_err(|_| {
        ToolCallError::failed("invalid_argument", "invalid launch_session arguments")
    })?;
    ensure_name(&args.machine_id).map_err(ToolCallError::from_server)?;
    validate_initial_prompt(args.initial_prompt.as_deref())?;
    if !ctx
        .effective_policy
        .allowed_target_profiles
        .contains(&args.profile_id)
    {
        return Err(ToolCallError::denied(
            "profile_not_allowed",
            "target profile is not permitted by agent tool policy",
        ));
    }
    let (_, target_profile): (_, Profile) = server
        .document("profiles", &args.profile_id.to_string())
        .await
        .map_err(ToolCallError::from_server)?;
    let child_id = SessionId::new();
    let reserved = reserve_spawn_slot(server, ctx, child_id, &target_profile, None, None).await?;
    let params = ChildLaunchParams {
        child_id,
        machine_id: args.machine_id,
        target_profile,
        harness: args.harness,
        workspace_path: args.workspace_path,
        model: args.model,
        account_id: args.account_id,
        approval_policy: args.approval_policy,
        initial_prompt: args.initial_prompt,
    };
    let outcome = match start_reserved_child(server, ctx, params, &reserved).await {
        Ok(outcome) => outcome,
        Err(error) => {
            let _ = server.rollback_child_spawn(ctx.session_id, child_id).await;
            return Err(error);
        }
    };
    let mut payload = json!({
        "session_id": child_id,
        "status": "pending",
        "spawn_depth": outcome.spawn_depth,
    });
    if let Some(dispatched) = outcome.initial_prompt_dispatched {
        payload["initial_prompt_dispatched"] = json!(dispatched);
    }
    Ok(ToolCallOutput {
        content: payload,
        target_session_id: Some(child_id),
        target_template_id: None,
        target_path: None,
    })
}

#[allow(clippy::too_many_lines)]
pub(super) async fn start_reserved_child(
    server: &Gatehouse,
    ctx: &AgentToolContext,
    params: ChildLaunchParams,
    reserved: &SessionSpawnLineage,
) -> Result<ChildStartOutcome, ToolCallError> {
    let (_, parent): (_, SessionRecord) = server
        .document("sessions", &ctx.session_id.to_string())
        .await
        .map_err(ToolCallError::from_server)?;
    if !params.target_profile.harnesses.contains(&params.harness) {
        return Err(ToolCallError::denied(
            "harness_forbidden",
            "target profile does not permit the requested harness",
        ));
    }
    if params.machine_id == parent.machine_id {
        let selected = Path::new(&params.workspace_path);
        let parent_ws = Path::new(&parent.start.request.workspace);
        if selected.starts_with(parent_ws) || parent_ws.starts_with(selected) {
            return Err(ToolCallError::failed(
                "workspace_overlap",
                "child workspace cannot overlap parent workspace on the same machine",
            ));
        }
    }
    let parent_policy = server
        .effective_session_policy(&ctx.owner_principal, ctx.session_id)
        .await
        .unwrap_or(parent.start.request.options.approval_policy);
    let policy_ceiling = ctx
        .effective_policy
        .max_child_approval_policy
        .map_or(parent_policy, |max| {
            strictest_approval_policy(parent_policy, max)
        });
    let chosen_policy = resolve_child_approval_policy(
        params.approval_policy,
        policy_ceiling,
        &params.target_profile.approval_policies,
    )?;
    let allowed_approval_policies: BTreeSet<ApprovalPolicy> = params
        .target_profile
        .approval_policies
        .iter()
        .copied()
        .filter(|&p| approval_policy_rank(p) <= approval_policy_rank(policy_ceiling))
        .collect();
    let allowed_actions: BTreeSet<SessionAction> = parent
        .start
        .request
        .allowed_actions
        .intersection(&params.target_profile.allowed_actions)
        .copied()
        .collect();
    if !allowed_actions.contains(&SessionAction::Start)
        || !allowed_actions.contains(&SessionAction::SendInput)
    {
        return Err(ToolCallError::denied(
            "actions_forbidden",
            "child lacks required start or input actions",
        ));
    }
    let parent_override = server
        .session_agent_tool_override(ctx.session_id)
        .await
        .map_err(ToolCallError::from_server)?;
    let child_override = build_child_override(
        parent_override.as_ref(),
        &ctx.effective_policy,
        &params.target_profile,
        reserved.inherited_max_spawn_depth,
    );
    let start = StartSessionEnvelope {
        idempotency_key: CommandId::new(),
        actor_id: ctx.actor_id,
        request: StartSessionRequest {
            session_id: params.child_id,
            profile_id: params.target_profile.id,
            owner_id: ctx.actor_id,
            harness: params.harness,
            workspace: params.workspace_path,
            execution: params.target_profile.execution.clone(),
            allowed_actions,
            options: HarnessOptions {
                approval_policy: chosen_policy,
                allowed_approval_policies,
                model: params.model,
                runtime: params.target_profile.runtime.clone(),
                ..HarnessOptions::default()
            },
            assets: params.target_profile.assets.clone(),
        },
    };
    let (start, credentials, binding) =
        resolve_child_credentials(server, ctx, &parent, params.account_id.as_deref(), start)
            .await?;
    server
        .start_configured_with_override(
            &ctx.owner_principal,
            &params.machine_id,
            start,
            credentials,
            binding,
            None,
            child_override,
        )
        .await
        .map_err(ToolCallError::from_server)?;
    stamp_child_session_metadata(
        server,
        params.child_id,
        ctx.session_id,
        reserved.spawn_depth,
    )
    .await
    .map_err(ToolCallError::from_server)?;
    let initial_prompt_dispatched =
        dispatch_initial_prompt(server, ctx, params.child_id, params.initial_prompt).await;
    Ok(ChildStartOutcome {
        spawn_depth: reserved.spawn_depth,
        initial_prompt_dispatched,
    })
}
