use std::sync::Arc;

use crate::CoreError;
use crate::manager::TerminalContext;
use crate::manager::services::PreparedServices;
use crate::manager::state::{SessionManager, SessionSlot};
use crate::session::ManagedSession;
use crate::supervision::{ActiveSessionPhase, unix_timestamp_seconds};

impl SessionManager {
    pub(super) async fn record_starting_port(
        &self,
        session_id: gatehouse_wire::SessionId,
        port: u16,
    ) {
        self.state
            .lock()
            .await
            .starting_internal_ports
            .entry(session_id)
            .or_default()
            .insert(port);
    }

    pub(super) async fn rollback_failed_start(
        &self,
        session_id: gatehouse_wire::SessionId,
        idempotency_key: gatehouse_wire::CommandId,
        home: &std::path::Path,
    ) {
        let now = unix_timestamp_seconds().unwrap_or(0);
        {
            let mut state = self.state.lock().await;
            state.sessions.remove(&session_id);
            state.starting_internal_ports.remove(&session_id);
            let mut next = state.snapshot.clone();
            next.active_sessions.remove(&session_id);
            next.start_receipts.remove(&idempotency_key);
            if self.ledger.save(&mut next, now).is_ok() {
                state.snapshot = next;
            }
        }
        self.state_changed.notify_one();
        let _ = self.paths.cleanup_home(home);
    }

    pub(super) async fn publish_started_session(
        &self,
        managed: Arc<ManagedSession>,
        idempotency_key: gatehouse_wire::CommandId,
    ) -> Result<(), CoreError> {
        let session_id = managed.session_id();
        let now = unix_timestamp_seconds()?;
        let persist_result = {
            let mut state = self.state.lock().await;
            let mut next = state.snapshot.clone();
            if let Some(active) = next.active_sessions.get_mut(&session_id) {
                active.phase = ActiveSessionPhase::Running;
            }
            match self.ledger.save(&mut next, now) {
                Ok(()) => {
                    state.snapshot = next;
                    let is_stopping = state.is_stopping;
                    state.starting_internal_ports.remove(&session_id);
                    state
                        .sessions
                        .insert(session_id, SessionSlot::Running(Arc::clone(&managed)));
                    Ok(is_stopping)
                }
                Err(error) => Err(error),
            }
        };
        let is_stopping = match persist_result {
            Ok(is_stopping) => is_stopping,
            Err(error) => {
                let _ = managed.driver.ensure_terminated().await;
                self.rollback_failed_start(session_id, idempotency_key, &managed.home)
                    .await;
                return Err(error);
            }
        };
        self.state_changed.notify_one();
        if is_stopping {
            return Err(CoreError::Conflict("orchestrator is stopping"));
        }
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_managed_session(
    request: gatehouse_wire::StartSessionRequest,
    workspace_prepared: Option<gatehouse_wire::WorkspacePrepared>,
    checkpoint_rules: Option<mochiba_checkpoint::CaptureRules>,
    git_pool: Option<std::path::PathBuf>,
    session_attachments: Option<Arc<dyn crate::SessionAttachmentSource>>,
    driver: Arc<dyn orch_driver::HarnessSession>,
    supervised_backend: Arc<crate::manager::supervise::SupervisedBackend>,
    home: std::path::PathBuf,
    assets: orch_assets::MaterializedAssets,
    filesystem: crate::manager::PreparedFilesystem,
    workspace: std::path::PathBuf,
    auth_refresh: Option<crate::manager::AuthRefreshState>,
    latest_turn: Arc<std::sync::Mutex<Option<gatehouse_wire::TurnId>>>,
    network_prompts: Option<Arc<orch_network::NetworkPromptHandle>>,
    network_events: Option<tokio::sync::mpsc::Receiver<gatehouse_wire::HarnessEvent>>,
    service_gateway: Option<Arc<orch_network::ServiceGateway>>,
    egress_policy: Option<Arc<tokio::sync::RwLock<mochiba_egress_engine::CompiledEgressPolicy>>>,
    egress_secrets: Option<Arc<crate::manager::egress_secrets::Tier1SecretResolver>>,
    internal_loopback_ports: std::collections::BTreeSet<u16>,
    mcp_bridge: Option<orch_mcp::SessionBridgeHandle>,
    external_mcp_proxies: Vec<orch_mcp::ExternalMcpProxyHandle>,
) -> Arc<ManagedSession> {
    Arc::new(ManagedSession::new(
        crate::session::SessionAssignment {
            checkpoint_rules,
            git_pool,
            workspace_prepared,
            session_attachments,
            profile_id: request.profile_id,
            session_id: request.session_id,
            owner_id: request.owner_id,
            harness: request.harness,
            allowed_actions: request.allowed_actions,
        },
        driver,
        supervised_backend,
        home,
        assets,
        filesystem,
        TerminalContext {
            workspace,
            execution: request.execution,
            runtime: request.options.runtime,
        },
        auth_refresh,
        latest_turn,
        network_prompts,
        network_events,
        service_gateway,
        egress_policy,
        egress_secrets,
        internal_loopback_ports,
        mcp_bridge,
        external_mcp_proxies,
    ))
}

pub(super) fn workspace_controls(
    prepared: &PreparedServices,
    root: &std::path::Path,
) -> (
    Option<mochiba_checkpoint::CaptureRules>,
    Option<std::path::PathBuf>,
) {
    let Some(binding) = prepared.services.workspace.as_ref() else {
        return (None, None);
    };
    let git_pool = binding
        .git
        .as_ref()
        .and_then(|g| g.worktree.as_ref())
        .zip(prepared.workspace.as_ref())
        .map(|(tree, placement)| {
            root.join(".control/git-worktrees")
                .join(format!("{}-{}.git", tree.pool, placement.commit))
        });
    (binding.checkpoint_rules.clone(), git_pool)
}
