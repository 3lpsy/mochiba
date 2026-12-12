use std::sync::Arc;

use gatehouse_wire::{EnsureValid, SessionId, StartSessionEnvelope};
use orch_driver::{DriverRegistry, HarnessDriver};
use orch_runtime::ExecutionBackend;
use tokio::sync::Mutex;

use crate::manager::services::{PreparedServices, SessionCredentials, SessionServices};
use crate::manager::state::{ManagerState, SessionManager, StartOutcome};
use crate::paths::SessionPaths;
use crate::policy::AuthorizedPaths;
use crate::receipt::ReceiptFingerprint;
use crate::supervision::{SupervisionConfig, SupervisionLedger};
use crate::{BackendRegistry, CoreError, OrchestratorPolicy};

pub(in crate::manager) enum StartReservation {
    Replay(SessionId),
    Launch {
        paths: AuthorizedPaths,
        backend: Arc<dyn ExecutionBackend>,
        driver: Arc<dyn HarnessDriver>,
    },
}

impl SessionManager {
    pub fn new(
        policy: OrchestratorPolicy,
        drivers: DriverRegistry,
        backends: BackendRegistry,
        session_home_root: impl Into<std::path::PathBuf>,
    ) -> Result<Self, CoreError> {
        Self::new_with_supervision(
            policy,
            drivers,
            backends,
            session_home_root,
            &SupervisionConfig::default(),
        )
    }

    pub fn new_with_supervision(
        policy: OrchestratorPolicy,
        drivers: DriverRegistry,
        backends: BackendRegistry,
        session_home_root: impl Into<std::path::PathBuf>,
        supervision: &SupervisionConfig,
    ) -> Result<Self, CoreError> {
        let paths = SessionPaths::new(session_home_root)?;
        let usage = orch_usage::Journal::open(&paths.usage_path(), 16 * 1024 * 1024)?;
        let (ledger, snapshot) = SupervisionLedger::open(
            &supervision.storage,
            &paths.supervision_path(),
            supervision.retention,
        )?;
        Ok(Self {
            usage: Arc::new(Mutex::new(usage)),
            ledger: Arc::new(ledger),
            policy,
            drivers,
            backends,
            paths,
            state: Arc::new(Mutex::new(ManagerState::from_snapshot(snapshot))),
            state_changed: Arc::new(tokio::sync::Notify::new()),
            reconcile: Arc::new(Mutex::new(())),
            shutdown: Arc::new(Mutex::new(())),
            session_attachments: None,
            is_service_tunnels_enabled: false,
            reserved_loopback_ports: std::collections::BTreeSet::new(),
        })
    }

    #[must_use]
    pub fn with_session_attachments(
        mut self,
        source: Arc<dyn crate::SessionAttachmentSource>,
    ) -> Self {
        self.session_attachments = Some(source);
        self
    }

    #[must_use]
    pub fn with_service_tunnels(mut self, is_enabled: bool) -> Self {
        self.is_service_tunnels_enabled = is_enabled;
        self
    }

    #[must_use]
    pub fn with_reserved_loopback_ports(mut self, ports: impl IntoIterator<Item = u16>) -> Self {
        self.reserved_loopback_ports.extend(ports);
        self
    }

    pub async fn start(&self, envelope: StartSessionEnvelope) -> Result<StartOutcome, CoreError> {
        self.start_with_services(envelope, SessionServices::default())
            .await
    }

    pub async fn start_with_credentials(
        &self,
        envelope: StartSessionEnvelope,
        broker: Arc<dyn orch_secrets::CredentialBroker>,
        secrets: orch_secrets::SessionSecrets,
    ) -> Result<StartOutcome, CoreError> {
        self.start_with_services(
            envelope,
            SessionServices {
                workspace_from: None,
                workspace: None,
                workspace_artifacts: None,
                workspace_credentials: None,
                session_attachments: None,
                credentials: Some(SessionCredentials {
                    broker,
                    refresher: None,
                    secrets,
                }),
                remote_assets: None,
                proxy: None,
                network: None,
                agent_tools: None,
                external_mcp: None,
            },
        )
        .await
    }

    pub async fn start_with_services(
        &self,
        envelope: StartSessionEnvelope,
        services: SessionServices,
    ) -> Result<StartOutcome, CoreError> {
        envelope.ensure_valid()?;
        services.ensure_assignment(&envelope, self.is_service_tunnels_enabled)?;
        let (prepared, staged_workspace) = self
            .prepare_workspace(
                &envelope,
                services.workspace.as_ref(),
                services.workspace_artifacts.as_deref(),
                services.workspace_credentials.as_deref(),
            )
            .await?;
        let credentials = services.credentials.as_ref().map(|value| &value.secrets);
        let proxy = services
            .proxy
            .as_ref()
            .map(|value| (&value.grant, value.ca.trust_pem()));
        let remote_assets: Vec<_> = services
            .remote_assets
            .as_ref()
            .map(|remote| {
                remote
                    .assets
                    .iter()
                    .map(|asset| {
                        (
                            asset.kind,
                            asset.placement,
                            &asset.target,
                            &asset.sha256,
                            &asset.source_id,
                            &asset.revision,
                            &asset.locator,
                            asset.is_approved,
                            asset
                                .credential
                                .as_ref()
                                .map(|lease| (&lease.credential_id, lease.version)),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        let network = services.network.as_ref().map(|value| {
            (
                &value.config,
                value.bind_address,
                value.prompt_timeout.as_millis(),
                value.is_tls_interception_enabled,
                value.is_service_tunnels_enabled,
            )
        });
        let fingerprint = ReceiptFingerprint::encode(&(
            &envelope,
            credentials,
            proxy,
            network,
            services.workspace_from,
            &services.workspace,
            &remote_assets,
        ))?;
        let (paths, backend, driver) = match self
            .reserve_start(
                &envelope,
                fingerprint,
                services.workspace.as_ref(),
                services.network.as_ref(),
            )
            .await?
        {
            StartReservation::Replay(session_id) => {
                return Ok(StartOutcome {
                    session_id,
                    is_replayed: true,
                });
            }
            StartReservation::Launch {
                paths,
                backend,
                driver,
            } => (paths, backend, driver),
        };

        // Keep ownership through caller cancellation; shutdown waits for the reservation.
        let manager = self.clone();
        let services = PreparedServices {
            services,
            workspace: prepared,
            staged_workspace,
        };
        let session_id = envelope.request.session_id.to_string();
        let launch = Box::pin(async move {
            Box::pin(manager.launch_reserved(envelope, paths, backend, driver, services)).await
        });
        let unit =
            gatehouse_trace_context::Unit::new(gatehouse_trace_context::Operation::SessionStart);
        tokio::spawn(gatehouse_trace_context::in_current_context(
            unit.with_session(&session_id)
                .run_reported(launch, CoreError::reason),
        ))
        .await
        .map_err(|_| CoreError::Conflict("session launch task failed"))?
    }
}
