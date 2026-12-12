use std::time::Duration;

use gatehouse_wire::{ActorId, AgentToolKind, HarnessKind, ProfileId, SessionId};
use mochiba_agent_tools_store::{
    AgentToolContext, AgentToolPolicyService as _, AgentToolTokens as _,
};
use mochiba_state::{Gatehouse, Principal, Profile, ServerError, SessionRecord, workers::Record};
use mochiba_workers::WorkerLeases as _;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use wire_workers::WorkerLeaseState;

use super::dispatch::ToolCallError;

#[derive(Serialize, Deserialize)]
pub(super) struct PendingJitSpawn {
    pub child_id: SessionId,
    pub parent_session_id: SessionId,
    pub owner_id: ActorId,
    pub harness: HarnessKind,
    pub profile_id: ProfileId,
    pub template_id: String,
    pub lease_id: Uuid,
    pub status: String,
}

/// Ensures reserved JIT worker leases are released if an RPC future is cancelled or errors.
pub(super) struct LeaseCleanupGuard {
    server: Gatehouse,
    actor: Principal,
    lease_id: Uuid,
    armed: bool,
}

impl LeaseCleanupGuard {
    pub(super) fn new(server: Gatehouse, actor: Principal, lease_id: Uuid) -> Self {
        Self {
            server,
            actor,
            lease_id,
            armed: true,
        }
    }

    pub(super) fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for LeaseCleanupGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let server = self.server.clone();
        let actor = self.actor.clone();
        let lease_id = self.lease_id;
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let _ = server.release_worker(&actor, lease_id).await;
            });
        }
    }
}

pub(super) fn resolve_jit_workspace(
    profile: &Profile,
    requested: Option<String>,
) -> Result<String, ToolCallError> {
    if let Some(path) = requested {
        return Ok(path);
    }
    if let Some(root) = profile.workspace_roots.first() {
        return Ok(root.clone());
    }
    if profile.execution.is_worker_identity() {
        return Ok("/workspace".into());
    }
    Err(ToolCallError::failed(
        "invalid_profile",
        "profile has no workspace root",
    ))
}

/// Re-verifies parent liveness, user auth epoch, and live policy after async JIT provisioning.
pub(super) async fn revalidate_async_jit_parent(
    server: &Gatehouse,
    ctx: &AgentToolContext,
    template_id: &str,
) -> Result<AgentToolContext, ServerError> {
    server
        .ensure_agent_tool_session_live(ctx.session_id)
        .await?;
    let (_, parent): (_, SessionRecord) = server
        .document("sessions", &ctx.session_id.to_string())
        .await?;
    let user_doc = server
        .store
        .get("users", &ctx.actor_id.to_string())
        .await?
        .ok_or(ServerError::Forbidden)?;
    let enabled = user_doc
        .value
        .get("enabled")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let auth_epoch = user_doc
        .value
        .get("auth_epoch")
        .and_then(serde_json::Value::as_u64)
        .ok_or(ServerError::Forbidden)?;
    if !enabled
        || auth_epoch != ctx.auth_epoch
        || parent
            .owner_auth_epoch
            .is_some_and(|epoch| epoch != auth_epoch)
    {
        return Err(ServerError::Forbidden);
    }
    let (_, _, effective_policy) = server.effective_agent_tool_policy(ctx.session_id).await?;
    if !effective_policy.enabled
        || !effective_policy
            .allowed_tools
            .contains(&AgentToolKind::LaunchJitOrchestrator)
        || !effective_policy
            .allowed_worker_templates
            .contains(template_id)
    {
        return Err(ServerError::Forbidden);
    }
    let mut refreshed = ctx.clone();
    refreshed.effective_policy = effective_policy;
    Ok(refreshed)
}

pub(super) async fn wait_for_worker_ready(
    server: &Gatehouse,
    lease_id: Uuid,
    timeout_secs: u64,
) -> Result<String, ToolCallError> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs);
    loop {
        // Register waiter before reading state so transitions during the read cannot be missed.
        let notified = server.changed.notified();
        tokio::pin!(notified);
        let state = read_lease_state(server, lease_id)
            .await
            .map_err(ToolCallError::from_server)?;
        match state {
            (WorkerLeaseState::Ready, machine_id) => return Ok(machine_id),
            (WorkerLeaseState::Releasing | WorkerLeaseState::Released, _) => {
                return Err(ToolCallError::failed(
                    "worker_released",
                    "JIT orchestrator lease failed or was released before becoming ready",
                ));
            }
            (WorkerLeaseState::Provisioning | WorkerLeaseState::Enrolling, _) => {}
        }
        let now_instant = tokio::time::Instant::now();
        if now_instant >= deadline {
            return Err(ToolCallError::failed(
                "worker_timeout",
                "timed out waiting for JIT orchestrator to become ready",
            ));
        }
        let remaining = (deadline - now_instant).min(Duration::from_secs(1));
        let _ = tokio::time::timeout(remaining, notified).await;
    }
}

async fn read_lease_state(
    server: &Gatehouse,
    lease_id: Uuid,
) -> Result<(WorkerLeaseState, String), ServerError> {
    let (_, row): (_, Record) = server
        .document("worker_leases", &lease_id.to_string())
        .await?;
    Ok((row.lease.state, row.lease.machine_id))
}
