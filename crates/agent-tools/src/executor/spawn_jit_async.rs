use gatehouse_wire::{SessionId, SessionSpawnLineage};
use mochiba_agent_tools_store::{AgentToolContext, AgentToolLineage as _, PENDING_SPAWNS_KIND};
use mochiba_state::{Gatehouse, Profile};
use serde_json::json;
use uuid::Uuid;

use super::dispatch::{ToolCallError, ToolCallOutput};
use super::spawn::{ChildLaunchParams, start_reserved_child};
use super::spawn_jit::{LaunchOrchestratorArgs, MAX_WAIT_READY_SECS};
use super::spawn_jit_wait::{
    LeaseCleanupGuard, PendingJitSpawn, revalidate_async_jit_parent, wait_for_worker_ready,
};

#[allow(clippy::too_many_arguments)]
pub(super) async fn start_async_jit(
    server: &Gatehouse,
    ctx: &AgentToolContext,
    args: LaunchOrchestratorArgs,
    target_profile: Profile,
    workspace_path: String,
    child_id: SessionId,
    lease_id: Uuid,
    reserved: SessionSpawnLineage,
    mut guard: LeaseCleanupGuard,
) -> Result<ToolCallOutput, ToolCallError> {
    let audit_tpl = Some(args.template_id.clone());
    let pending = PendingJitSpawn {
        child_id,
        parent_session_id: ctx.session_id,
        owner_id: ctx.actor_id,
        harness: args.harness,
        profile_id: target_profile.id,
        template_id: args.template_id.clone(),
        lease_id,
        status: "provisioning".into(),
    };
    if let Err(error) = server
        .save(PENDING_SPAWNS_KIND, &child_id.to_string(), None, &pending)
        .await
    {
        let _ = server.rollback_child_spawn(ctx.session_id, child_id).await;
        return Err(ToolCallError::from_server(error).with_template(audit_tpl));
    }
    guard.disarm();
    let bg_server = server.clone();
    let bg_ctx = ctx.clone();
    let bg_template_id = args.template_id.clone();
    let bg_timeout = args
        .wait_ready_timeout_secs
        .unwrap_or(MAX_WAIT_READY_SECS)
        .clamp(5, MAX_WAIT_READY_SECS);
    tokio::spawn(async move {
        let mut bg_guard =
            LeaseCleanupGuard::new(bg_server.clone(), bg_ctx.owner_principal.clone(), lease_id);
        let outcome = match wait_for_worker_ready(&bg_server, lease_id, bg_timeout).await {
            Ok(machine_id) => {
                match revalidate_async_jit_parent(&bg_server, &bg_ctx, &bg_template_id).await {
                    Ok(live_ctx) => {
                        let params = ChildLaunchParams {
                            child_id,
                            machine_id,
                            target_profile,
                            harness: args.harness,
                            workspace_path,
                            model: args.model,
                            account_id: args.account_id,
                            approval_policy: args.approval_policy,
                            initial_prompt: args.initial_prompt,
                        };
                        match start_reserved_child(&bg_server, &live_ctx, params, &reserved).await {
                            Ok(_) => {
                                bg_guard.disarm();
                                "started"
                            }
                            Err(_) => "failed",
                        }
                    }
                    Err(_) => "failed",
                }
            }
            Err(_) => "failed",
        };
        if outcome == "failed" {
            let _ = bg_server
                .rollback_child_spawn(bg_ctx.session_id, child_id)
                .await;
        }
        if let Ok((doc, mut rec)) = bg_server
            .document::<PendingJitSpawn>(PENDING_SPAWNS_KIND, &child_id.to_string())
            .await
        {
            rec.status = outcome.into();
            let _ = bg_server
                .save(
                    PENDING_SPAWNS_KIND,
                    &child_id.to_string(),
                    Some(doc.revision),
                    &rec,
                )
                .await;
        }
    });
    Ok(ToolCallOutput {
        content: json!({
            "session_id": child_id,
            "lease_id": lease_id,
            "template_id": args.template_id,
            "status": "provisioning",
        }),
        target_session_id: Some(child_id),
        target_template_id: audit_tpl,
        target_path: None,
    })
}
