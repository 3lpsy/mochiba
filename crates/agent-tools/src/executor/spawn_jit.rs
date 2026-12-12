use gatehouse_wire::{ApprovalPolicy, HarnessKind, SessionId, is_valid_template_segment};
use mochiba_agent_tools_store::{AgentToolContext, AgentToolLineage as _};
use mochiba_state::{Gatehouse, Profile};
use mochiba_workers::WorkerLeases as _;
use serde::Deserialize;
use serde_json::{Value, json};
use wire_workers::LeaseRequest;

use super::dispatch::{ToolCallError, ToolCallOutput};
use super::spawn::{ChildLaunchParams, start_reserved_child};
use super::spawn_helpers::{reserve_spawn_slot, validate_initial_prompt};
use super::spawn_jit_async::start_async_jit;
use super::spawn_jit_wait::{LeaseCleanupGuard, resolve_jit_workspace, wait_for_worker_ready};

const DEFAULT_WAIT_READY_SECS: u64 = 45;
pub(super) const MAX_WAIT_READY_SECS: u64 = 300;

fn default_wait_for_ready() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LaunchOrchestratorArgs {
    pub template_id: String,
    pub harness: HarnessKind,
    #[serde(default)]
    pub workspace_path: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub approval_policy: Option<ApprovalPolicy>,
    #[serde(default)]
    pub initial_prompt: Option<String>,
    #[serde(default = "default_wait_for_ready")]
    pub wait_for_ready: bool,
    #[serde(default)]
    pub wait_ready_timeout_secs: Option<u64>,
}

#[allow(clippy::too_many_lines)]
pub(super) async fn launch_orchestrator_session(
    server: &Gatehouse,
    ctx: &AgentToolContext,
    arguments: Value,
) -> Result<ToolCallOutput, ToolCallError> {
    let mut args: LaunchOrchestratorArgs = serde_json::from_value(arguments).map_err(|_| {
        ToolCallError::failed(
            "invalid_argument",
            "invalid launch_orchestrator_session arguments",
        )
    })?;
    if !is_valid_template_segment(&args.template_id) {
        return Err(ToolCallError::failed(
            "invalid_argument",
            "invalid template_id",
        ));
    }
    let audit_tpl = Some(args.template_id.clone());
    validate_initial_prompt(args.initial_prompt.as_deref())
        .map_err(|e| e.with_template(audit_tpl.clone()))?;
    if !ctx
        .effective_policy
        .allowed_worker_templates
        .contains(&args.template_id)
    {
        return Err(ToolCallError::denied(
            "template_not_allowed",
            "worker template is not permitted by agent tool policy",
        )
        .with_template(audit_tpl));
    }
    let template = server
        .worker_template(&ctx.owner_principal, &args.template_id)
        .await
        .map_err(|e| ToolCallError::from_server(e).with_template(audit_tpl.clone()))?;
    let profile_id = template.summary.profile_id;
    let (_, target_profile): (_, Profile) = server
        .document("profiles", &profile_id.to_string())
        .await
        .map_err(|e| ToolCallError::from_server(e).with_template(audit_tpl.clone()))?;
    let workspace_path = resolve_jit_workspace(&target_profile, args.workspace_path.take())
        .map_err(|e| e.with_template(audit_tpl.clone()))?;

    let child_id = SessionId::new();
    let lease_uuid = child_id.as_uuid();
    let reserved = reserve_spawn_slot(
        server,
        ctx,
        child_id,
        &target_profile,
        Some(lease_uuid),
        audit_tpl.clone(),
    )
    .await
    .map_err(|e| e.with_template(audit_tpl.clone()))?;

    let lease = match server
        .request_worker(
            &ctx.owner_principal,
            lease_uuid,
            &LeaseRequest {
                template_id: args.template_id.clone(),
                session_id: Some(child_id),
            },
        )
        .await
    {
        Ok(lease) => lease,
        Err(error) => {
            let _ = server.rollback_child_spawn(ctx.session_id, child_id).await;
            return Err(ToolCallError::from_server(error).with_template(audit_tpl));
        }
    };
    let mut guard = LeaseCleanupGuard::new(server.clone(), ctx.owner_principal.clone(), lease.id);

    if !args.wait_for_ready {
        return start_async_jit(
            server,
            ctx,
            args,
            target_profile,
            workspace_path,
            child_id,
            lease.id,
            reserved,
            guard,
        )
        .await;
    }

    let timeout_secs = args
        .wait_ready_timeout_secs
        .unwrap_or(DEFAULT_WAIT_READY_SECS)
        .clamp(1, MAX_WAIT_READY_SECS);
    let machine_id = match wait_for_worker_ready(server, lease.id, timeout_secs).await {
        Ok(machine_id) => machine_id,
        Err(error) => {
            let _ = server.rollback_child_spawn(ctx.session_id, child_id).await;
            return Err(error.with_template(audit_tpl));
        }
    };
    let params = ChildLaunchParams {
        child_id,
        machine_id: machine_id.clone(),
        target_profile,
        harness: args.harness,
        workspace_path,
        model: args.model,
        account_id: args.account_id,
        approval_policy: args.approval_policy,
        initial_prompt: args.initial_prompt,
    };
    let outcome = match start_reserved_child(server, ctx, params, &reserved).await {
        Ok(outcome) => outcome,
        Err(error) => {
            let _ = server.rollback_child_spawn(ctx.session_id, child_id).await;
            return Err(error.with_template(audit_tpl));
        }
    };
    guard.disarm();
    let mut payload = json!({
        "session_id": child_id,
        "lease_id": lease.id,
        "machine_id": machine_id,
        "template_id": args.template_id,
        "status": "pending",
        "spawn_depth": outcome.spawn_depth,
    });
    if let Some(dispatched) = outcome.initial_prompt_dispatched {
        payload["initial_prompt_dispatched"] = json!(dispatched);
    }
    Ok(ToolCallOutput {
        content: payload,
        target_session_id: Some(child_id),
        target_template_id: audit_tpl,
        target_path: None,
    })
}
