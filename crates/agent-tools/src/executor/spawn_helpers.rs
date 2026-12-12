use std::collections::BTreeSet;

use gatehouse_wire::{
    AgentToolPolicy, ApprovalPolicy, SessionAgentToolOverride, SessionId, SessionSpawnLineage,
    approval_policy_rank, strictest_approval_policy,
};
use mochiba_agent_tools_store::{
    AgentToolContext, AgentToolLineage as _, AgentToolTokens as _, ReserveChildSpawn,
    SpawnReserveError,
};
use mochiba_conversations::ConversationEnding as _;
use mochiba_state::{Gatehouse, Profile, ServerError, SessionRecord, streams::CatalogSignal};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::dispatch::{ToolCallError, ToolCallOutput};

const MAX_INITIAL_PROMPT_BYTES: usize = 32_768;

pub(super) fn validate_initial_prompt(prompt: Option<&str>) -> Result<(), ToolCallError> {
    if let Some(text) = prompt
        && (text.len() > MAX_INITIAL_PROMPT_BYTES || text.bytes().any(|b| b == 0))
    {
        return Err(ToolCallError::failed(
            "invalid_argument",
            "initial_prompt must be at most 32 KiB and contain no NUL bytes",
        ));
    }
    Ok(())
}

pub(super) fn ensure_profile_launchable(
    ctx: &AgentToolContext,
    target_profile: &Profile,
) -> Result<(), ToolCallError> {
    if !target_profile.enabled
        || !ctx.owner_principal.is_profile_allowed(target_profile.id)
        || !ctx
            .owner_principal
            .is_target_allowed(&target_profile.execution)
    {
        return Err(ToolCallError::denied(
            "profile_forbidden",
            "owner does not have permission to launch target profile",
        ));
    }
    Ok(())
}

pub(super) async fn reserve_spawn_slot(
    server: &Gatehouse,
    ctx: &AgentToolContext,
    child_id: SessionId,
    target_profile: &Profile,
    worker_lease_id: Option<Uuid>,
    template_id: Option<String>,
) -> Result<SessionSpawnLineage, ToolCallError> {
    ensure_profile_launchable(ctx, target_profile)?;
    server
        .reserve_child_spawn(ReserveChildSpawn {
            parent_id: ctx.session_id,
            child_id,
            owner_id: ctx.actor_id,
            parent_effective: &ctx.effective_policy,
            target_profile_max_depth: target_profile.agent_tools.limits.max_spawn_depth,
            worker_lease_id,
            template_id,
        })
        .await
        .map_err(|err| match err {
            SpawnReserveError::Quota { code, message } => ToolCallError::denied(code, message),
            SpawnReserveError::Server(server_err) => ToolCallError::from_server(server_err),
        })
}

/// Computes a narrowing-only child override inheriting parent restrictions and depth ceiling.
pub(super) fn build_child_override(
    parent_override: Option<&SessionAgentToolOverride>,
    parent_effective: &AgentToolPolicy,
    target_profile: &Profile,
    inherited_max_depth: u8,
) -> Option<SessionAgentToolOverride> {
    let target = &target_profile.agent_tools;
    if !target.enabled {
        return None;
    }
    let mut child = SessionAgentToolOverride::default();
    if let Some(ov) = parent_override {
        if ov.enabled == Some(false) {
            child.enabled = Some(false);
        }
        if let Some(tools) = &ov.allowed_tools {
            child.allowed_tools = Some(target.allowed_tools.intersection(tools).copied().collect());
        }
        if let Some(scope) = ov.cross_session_scope {
            child.cross_session_scope = Some(target.cross_session_scope.min(scope));
        }
        if ov.allow_explicit_grants == Some(false) {
            child.allow_explicit_grants = Some(false);
        }
        if let Some(ids) = &ov.allowed_session_ids {
            child.allowed_session_ids = Some(
                target
                    .allowed_session_ids
                    .intersection(ids)
                    .copied()
                    .collect(),
            );
        }
        if let Some(profiles) = &ov.allowed_target_profiles {
            child.allowed_target_profiles = Some(
                target
                    .allowed_target_profiles
                    .intersection(profiles)
                    .copied()
                    .collect(),
            );
        }
        if let Some(templates) = &ov.allowed_worker_templates {
            child.allowed_worker_templates = Some(
                target
                    .allowed_worker_templates
                    .intersection(templates)
                    .cloned()
                    .collect(),
            );
        }
        if let Some(policy) = ov.max_child_approval_policy {
            child.max_child_approval_policy = Some(
                target
                    .max_child_approval_policy
                    .map_or(policy, |t| strictest_approval_policy(t, policy)),
            );
        }
    }
    let mut limits = target.limits.intersect(&parent_effective.limits);
    limits.max_spawn_depth = limits.max_spawn_depth.min(inherited_max_depth);
    if limits != target.limits {
        child.limits = Some(limits);
    }
    (child != SessionAgentToolOverride::default()).then_some(child)
}

pub(super) fn resolve_child_approval_policy(
    requested: Option<ApprovalPolicy>,
    ceiling: ApprovalPolicy,
    allowed: &BTreeSet<ApprovalPolicy>,
) -> Result<ApprovalPolicy, ToolCallError> {
    let ceiling_rank = approval_policy_rank(ceiling);
    if let Some(policy) = requested {
        if approval_policy_rank(policy) > ceiling_rank || !allowed.contains(&policy) {
            return Err(ToolCallError::denied(
                "approval_policy_escalation",
                "requested child approval policy exceeds parent or profile ceiling",
            ));
        }
        return Ok(policy);
    }
    allowed
        .iter()
        .copied()
        .filter(|&p| approval_policy_rank(p) <= ceiling_rank)
        .max_by_key(|&p| approval_policy_rank(p))
        .ok_or_else(|| {
            ToolCallError::denied(
                "approval_policy_unavailable",
                "target profile has no approval policy within the ceiling",
            )
        })
}

pub(super) async fn stamp_child_session_metadata(
    server: &Gatehouse,
    child_id: SessionId,
    parent_id: SessionId,
    spawn_depth: u8,
) -> Result<(), ServerError> {
    let owner_id = {
        let _guard = server.mutation.lock().await;
        let (doc, mut record): (_, SessionRecord) =
            server.document("sessions", &child_id.to_string()).await?;
        record.parent_session_id = Some(parent_id);
        record.spawn_depth = spawn_depth;
        record.spawned_by_agent = true;
        server
            .save(
                "sessions",
                &child_id.to_string(),
                Some(doc.revision),
                &record,
            )
            .await?;
        record.owner_id
    };
    server.streams.publish_catalog(
        owner_id,
        CatalogSignal::Upsert {
            session_id: child_id,
        },
    );
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StopSessionArgs {
    session_id: SessionId,
}

pub(super) async fn stop_session(
    server: &Gatehouse,
    ctx: &AgentToolContext,
    arguments: Value,
) -> Result<ToolCallOutput, ToolCallError> {
    let args: StopSessionArgs = serde_json::from_value(arguments)
        .map_err(|_| ToolCallError::failed("invalid_argument", "invalid stop_session arguments"))?;
    let is_descendant = server
        .is_descendant_of(ctx.session_id, args.session_id)
        .await
        .map_err(|e| ToolCallError::from_server(e).with_target(Some(args.session_id), None))?;
    if !is_descendant {
        return Err(ToolCallError::denied(
            "not_descendant",
            "can only stop child or descendant sessions spawned by this session",
        )
        .with_target(Some(args.session_id), None));
    }
    let ending = server
        .end_session(&ctx.owner_principal, args.session_id)
        .await
        .map_err(|e| ToolCallError::from_server(e).with_target(Some(args.session_id), None))?;
    let _ = server.revoke_session_tool_tokens(args.session_id).await;
    Ok(ToolCallOutput {
        content: json!({
            "session_id": args.session_id,
            "status": ending.status,
        }),
        target_session_id: Some(args.session_id),
        target_template_id: None,
        target_path: None,
    })
}
