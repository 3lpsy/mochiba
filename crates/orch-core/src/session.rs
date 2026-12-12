use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use gatehouse_wire::{
    ActorId, CommandId, HarnessEvent, HarnessKind, SessionAction, SessionId, TurnId,
};
use orch_assets::MaterializedAssets;
use orch_driver::HarnessSession;
use orch_network::NetworkPromptHandle;
use tokio::sync::{Mutex, Notify, mpsc};
use tokio::task::JoinHandle;

use crate::receipt::ReceiptFingerprint;
pub(crate) use crate::session_types::{EventStreamState, SessionAssignment};

pub(crate) struct ManagedSession {
    pub(crate) git_pool: Option<PathBuf>,
    pub(crate) git_export: Mutex<Option<orch_git::Export>>,
    pub(crate) checkpoint_rules: Option<mochiba_checkpoint::CaptureRules>,
    pub(crate) latest_turn: Arc<std::sync::Mutex<Option<TurnId>>>,
    pub(crate) editor: Mutex<Option<orch_editor::Editor>>,
    pub(crate) event_stream: Mutex<EventStreamState>,
    pub(crate) suspended: tokio::sync::watch::Sender<bool>,
    pub(crate) network_prompts: Option<Arc<NetworkPromptHandle>>,
    pub(crate) service_gateway: Option<Arc<orch_network::ServiceGateway>>,
    pub(crate) egress_policy:
        Option<Arc<tokio::sync::RwLock<mochiba_egress_engine::CompiledEgressPolicy>>>,
    pub(crate) egress_secrets: Option<Arc<crate::manager::egress_secrets::Tier1SecretResolver>>,
    pub(crate) internal_loopback_ports: BTreeSet<u16>,
    pub(crate) tunnel_controller: ActorId,
    pub(crate) tunnel_authority: Arc<mochiba_tunnel::RelayAuthority>,
    pub(crate) tunnels_revoked: tokio::sync::watch::Sender<bool>,
    driver_pump: JoinHandle<()>,
    is_event_stream_failed: AtomicBool,
    session_id: SessionId,
    owner_id: ActorId,
    harness: HarnessKind,
    allowed_actions: BTreeSet<SessionAction>,
    pub(crate) driver: Arc<dyn HarnessSession>,
    pub(crate) supervised_backend: Arc<crate::manager::supervise::SupervisedBackend>,
    pub(crate) profile_id: gatehouse_wire::ProfileId,
    pub(crate) home: PathBuf,
    pub(crate) terminal_context: crate::manager::TerminalContext,
    pub(crate) terminals:
        Mutex<BTreeMap<gatehouse_wire::RequestId, crate::manager::ManagedTerminal>>,
    pub(crate) filesystem: crate::manager::PreparedFilesystem,
    pub(crate) session_attachments: Option<Arc<dyn crate::SessionAttachmentSource>>,
    pub(crate) assets: Mutex<Option<MaterializedAssets>>,
    pub(crate) auth_refresh: Mutex<Option<crate::manager::AuthRefreshState>>,
    pub(crate) mcp_bridge: Mutex<Option<orch_mcp::SessionBridgeHandle>>,
    pub(crate) external_mcp_proxies: Mutex<Vec<orch_mcp::ExternalMcpProxyHandle>>,
    pub(crate) command_receipts: Mutex<BTreeMap<CommandId, ReceiptFingerprint>>,
    is_stopping: AtomicBool,
    is_stopped: AtomicBool,
    sequence: AtomicU64,
}

impl Drop for ManagedSession {
    fn drop(&mut self) {
        self.driver_pump.abort();
        if let Some(prompts) = &self.network_prompts {
            prompts.shutdown();
        }
        self.shutdown_tunnels();
    }
}

impl ManagedSession {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        assignment: SessionAssignment,
        driver: Arc<dyn HarnessSession>,
        supervised_backend: Arc<crate::manager::supervise::SupervisedBackend>,
        home: PathBuf,
        assets: MaterializedAssets,
        filesystem: crate::manager::PreparedFilesystem,
        terminal_context: crate::manager::TerminalContext,
        auth_refresh: Option<crate::manager::AuthRefreshState>,
        latest_turn: Arc<std::sync::Mutex<Option<TurnId>>>,
        network_prompts: Option<Arc<NetworkPromptHandle>>,
        network_events: Option<mpsc::Receiver<HarnessEvent>>,
        service_gateway: Option<Arc<orch_network::ServiceGateway>>,
        egress_policy: Option<
            Arc<tokio::sync::RwLock<mochiba_egress_engine::CompiledEgressPolicy>>,
        >,
        egress_secrets: Option<Arc<crate::manager::egress_secrets::Tier1SecretResolver>>,
        internal_loopback_ports: BTreeSet<u16>,
        mcp_bridge: Option<orch_mcp::SessionBridgeHandle>,
        external_mcp_proxies: Vec<orch_mcp::ExternalMcpProxyHandle>,
    ) -> Self {
        let tunnel_controller = ActorId::new();
        let tunnel_authority = Arc::new(
            mochiba_tunnel::RelayAuthority::new(tunnel_controller, 128)
                .expect("valid tunnel authority parameters"),
        );
        let (tunnels_revoked, _) = tokio::sync::watch::channel(false);
        let (suspended, pump_suspended) = tokio::sync::watch::channel(false);
        let (driver_tx, driver_rx) = mpsc::channel(1);
        let driver_demand = Arc::new(Notify::new());
        let pump_demand = Arc::clone(&driver_demand);
        let pump_driver = Arc::clone(&driver);
        // Demand-driven pump avoids eager prefetch while isolating driver.next_event() from select! cancellation.
        let driver_pump = tokio::spawn(async move {
            loop {
                pump_demand.notified().await;
                let next = crate::manager::active_event::poll_when_active(
                    pump_driver.next_event(),
                    pump_suspended.clone(),
                )
                .await;
                let is_terminal = !matches!(&next, Ok(Some(_)));
                if driver_tx.send(next).await.is_err() || is_terminal {
                    break;
                }
            }
        });
        Self {
            git_export: Mutex::new(None),
            git_pool: assignment.git_pool,
            checkpoint_rules: assignment.checkpoint_rules,
            latest_turn,
            editor: Mutex::new(None),
            event_stream: Mutex::new(EventStreamState {
                initial: assignment
                    .workspace_prepared
                    .map(|workspace| HarnessEvent::WorkspacePrepared { workspace }),
                pending: None,
                is_failure_status_emitted: false,
                driver_events: driver_rx,
                driver_demand,
                driver_requested: false,
                network_events,
                driver_closed: false,
            }),
            suspended,
            network_prompts,
            service_gateway,
            egress_policy,
            egress_secrets,
            internal_loopback_ports,
            tunnel_controller,
            tunnel_authority,
            tunnels_revoked,
            driver_pump,
            is_event_stream_failed: AtomicBool::new(false),
            session_id: assignment.session_id,
            profile_id: assignment.profile_id,
            owner_id: assignment.owner_id,
            harness: assignment.harness,
            allowed_actions: assignment.allowed_actions,
            driver,
            supervised_backend,
            home,
            filesystem,
            session_attachments: assignment.session_attachments,
            terminal_context,
            terminals: Mutex::new(BTreeMap::new()),
            assets: Mutex::new(Some(assets)),
            auth_refresh: Mutex::new(auth_refresh),
            mcp_bridge: Mutex::new(mcp_bridge),
            external_mcp_proxies: Mutex::new(external_mcp_proxies),
            command_receipts: Mutex::new(BTreeMap::new()),
            is_stopping: AtomicBool::new(false),
            is_stopped: AtomicBool::new(false),
            sequence: AtomicU64::new(0),
        }
    }

    pub(crate) fn mark_network_ready(&self) {
        if let Some(prompts) = &self.network_prompts {
            prompts.mark_ready();
        }
    }

    pub(crate) fn shutdown_network_prompts(&self) {
        if let Some(prompts) = &self.network_prompts {
            prompts.shutdown();
        }
    }

    /// Synchronously revokes all active tunnel grants and service gateway connections for this session.
    pub(crate) fn shutdown_tunnels(&self) {
        self.tunnels_revoked.send_replace(true);
        let _ = self
            .tunnel_authority
            .revoke_session(self.tunnel_controller, self.session_id);
        if let Some(gateway) = &self.service_gateway {
            gateway.revoke_all();
        }
    }

    /// Revokes active tunnel grants after a control disconnect without permanently locking future reconnects.
    pub(crate) fn disconnect_tunnels(&self) {
        let _ = self
            .tunnel_authority
            .revoke_session(self.tunnel_controller, self.session_id);
    }

    pub(crate) fn abort_driver_pump(&self) {
        self.driver_pump.abort();
    }
    pub(crate) fn session_id(&self) -> SessionId {
        self.session_id
    }
    pub(crate) fn owner_id(&self) -> ActorId {
        self.owner_id
    }
    pub(crate) fn harness(&self) -> HarnessKind {
        self.harness
    }
    pub(crate) fn is_action_allowed(&self, action: SessionAction) -> bool {
        self.allowed_actions.contains(&action)
    }
    pub(crate) fn next_sequence(&self) -> u64 {
        self.sequence.fetch_add(1, Ordering::SeqCst) + 1
    }
    pub(crate) fn is_event_stream_failed(&self) -> bool {
        self.is_event_stream_failed.load(Ordering::SeqCst)
    }
    pub(crate) fn ensure_event_stream_failed(&self) {
        self.is_event_stream_failed.store(true, Ordering::SeqCst);
    }
    pub(crate) fn is_stopping(&self) -> bool {
        self.is_stopping.load(Ordering::SeqCst)
    }
    pub(crate) fn ensure_stopping(&self) {
        self.is_stopping.store(true, Ordering::SeqCst);
    }
    pub(crate) fn is_stopped(&self) -> bool {
        self.is_stopped.load(Ordering::SeqCst)
    }
    pub(crate) fn ensure_stopped(&self) {
        self.is_stopped.store(true, Ordering::SeqCst);
    }
    pub(crate) fn allowed_actions(&self) -> &BTreeSet<SessionAction> {
        &self.allowed_actions
    }
}
