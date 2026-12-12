use super::services::SessionNetwork;
use super::start::StartReservation;
use super::state::{SessionManager, SessionSlot};
use crate::CoreError;
use crate::receipt::ReceiptFingerprint;
use crate::supervision::{
    ActiveSessionPhase, PersistedActiveSession, PersistedStartReceipt, unix_timestamp_seconds,
};
use gatehouse_wire::{ExecutionTarget, RuntimeCapability, StartSessionEnvelope, TlsInspection};
use orch_driver::DriverLaunchContext;
use orch_runtime::{BackendKind, NetworkIsolationSpec, NetworkPolicy, RuntimeError};
use std::collections::BTreeSet;
use std::net::SocketAddr;

impl SessionManager {
    #[allow(clippy::too_many_lines)]
    pub(super) async fn reserve_start(
        &self,
        envelope: &StartSessionEnvelope,
        fingerprint: ReceiptFingerprint,
        workspace: Option<&gatehouse_wire::WorkspaceBinding>,
        network: Option<&SessionNetwork>,
    ) -> Result<StartReservation, CoreError> {
        let mut state = self.state.lock().await;
        if state.is_stopping {
            return Err(CoreError::Conflict("orchestrator is stopping"));
        }
        if !state.pending_reconciliation.is_empty() {
            return Err(CoreError::Conflict(
                "persisted sessions require reconciliation",
            ));
        }
        if let Some(reservation) = check_existing_start(&state, envelope, fingerprint)? {
            return Ok(reservation);
        }
        let harness_count = state
            .sessions
            .values()
            .filter(|slot| slot.harness() == envelope.request.harness)
            .count();
        let paths = self
            .policy
            .authorize_start(envelope, state.sessions.len(), harness_count)?;
        super::workspace::ensure_workspace_binding(&self.policy, &paths, workspace)?;
        let backend = self
            .backends
            .get(backend_kind(&envelope.request.execution))?;
        let driver = self.drivers.get(envelope.request.harness)?;
        let home = self.paths.home(envelope.request.session_id);
        let mut preflight = DriverLaunchContext {
            session_id: envelope.request.session_id,
            harness: envelope.request.harness,
            workspace: paths.workspace.clone(),
            home: home.clone(),
            execution: envelope.request.execution.clone(),
            options: envelope.request.options.clone(),
            resume_provider_session_id: None,
            mcp_bridge: None,
            staged_workspace: None,
            external_mcp_servers: Vec::new(),
        }
        .launch_spec(backend.kind(), "gatehouse-preflight")?;
        apply_preflight_capabilities(
            &mut preflight,
            backend.as_ref(),
            network,
            self.is_service_tunnels_enabled,
        )?;
        backend
            .ensure_supported(&preflight)
            .map_err(orch_driver::DriverError::from)?;
        let now = unix_timestamp_seconds()?;
        Self::ensure_fresh_home(&home)?;
        let mut next = state.snapshot.clone();
        next.active_sessions.insert(
            envelope.request.session_id,
            PersistedActiveSession {
                session_id: envelope.request.session_id,
                harness: envelope.request.harness,
                backend: backend.kind(),
                phase: ActiveSessionPhase::Starting,
                started_at_unix_seconds: now,
                runtimes: Vec::new(),
            },
        );
        next.start_receipts.insert(
            envelope.idempotency_key,
            PersistedStartReceipt {
                session_id: envelope.request.session_id,
                fingerprint: fingerprint.as_bytes(),
                recorded_at_unix_seconds: now,
            },
        );
        if let Err(error) = self.ledger.save(&mut next, now) {
            let _ = self.paths.cleanup_home(&home);
            return Err(error);
        }
        state.snapshot = next;
        state.sessions.insert(
            envelope.request.session_id,
            SessionSlot::Starting {
                harness: envelope.request.harness,
            },
        );
        Ok(StartReservation::Launch {
            paths,
            backend,
            driver,
        })
    }
}

fn check_existing_start(
    state: &super::state::ManagerState,
    envelope: &StartSessionEnvelope,
    fingerprint: ReceiptFingerprint,
) -> Result<Option<StartReservation>, CoreError> {
    if let Some(receipt) = state.snapshot.start_receipts.get(&envelope.idempotency_key) {
        if ReceiptFingerprint::from_bytes(receipt.fingerprint) == fingerprint {
            let session_id = receipt.session_id;
            return match state.sessions.get(&session_id) {
                Some(SessionSlot::Running(_)) => Ok(Some(StartReservation::Replay(session_id))),
                Some(SessionSlot::Starting { .. }) => {
                    Err(CoreError::Conflict("session is still starting"))
                }
                None => Err(CoreError::SessionUnavailable),
            };
        }
        return Err(CoreError::Conflict("idempotency key was reused"));
    }
    if state
        .snapshot
        .is_start_key_below_floor(envelope.idempotency_key)
    {
        return Err(CoreError::Conflict(
            "idempotency key is older than retention floor",
        ));
    }
    if state.sessions.contains_key(&envelope.request.session_id)
        || state
            .snapshot
            .is_session_retired(envelope.request.session_id)
    {
        return Err(CoreError::Conflict("session ID already exists"));
    }
    Ok(None)
}

fn apply_preflight_capabilities(
    preflight: &mut orch_runtime::LaunchSpec,
    backend: &dyn orch_runtime::ExecutionBackend,
    network: Option<&SessionNetwork>,
    is_service_tunnels_enabled: bool,
) -> Result<(), CoreError> {
    let mut provided_caps = if let Some(net) = network {
        preflight_proxy_capabilities(backend.kind(), net)?
    } else {
        BTreeSet::new()
    };
    if is_service_tunnels_enabled && backend.kind() == BackendKind::Local {
        provided_caps.insert(RuntimeCapability::ServiceTunnels);
    }
    if network.is_some() || !provided_caps.is_empty() {
        let mut combined = backend.capabilities();
        combined.extend(provided_caps.iter().copied());
        if !preflight.required_capabilities.is_subset(&combined) {
            return Err(orch_driver::DriverError::from(RuntimeError::Unsupported(
                "required runtime capabilities",
            ))
            .into());
        }
        for cap in &provided_caps {
            preflight.required_capabilities.remove(cap);
        }
        if let Some(net) = network
            && preflight.network == NetworkPolicy::Policy
        {
            if backend
                .capabilities()
                .contains(&RuntimeCapability::NetworkIsolation)
            {
                preflight.network_isolation = Some(NetworkIsolationSpec {
                    session_key: "gh-preflight".to_owned(),
                    proxy_address: SocketAddr::new(net.bind_address, 8080),
                    dns_servers: net.dns_servers.clone(),
                    is_cluster_dns_allowed: net.is_cluster_dns_allowed,
                    extra_allowed_tcp: Vec::new(),
                });
            } else {
                preflight.network = NetworkPolicy::Outbound;
            }
        }
    }
    Ok(())
}

fn preflight_proxy_capabilities(
    kind: BackendKind,
    network: &SessionNetwork,
) -> Result<BTreeSet<RuntimeCapability>, CoreError> {
    if network.bind_address.is_unspecified() || network.bind_address.is_multicast() {
        return Err(CoreError::Unauthorized(
            "proxy bind address must be a specific unicast IP",
        ));
    }
    let is_tier2 = network.config.placement == gatehouse_wire::EgressPlacement::Gatehouse;
    match kind {
        BackendKind::Local => {}
        BackendKind::Bwrap if network.bind_address.is_loopback() => {}
        BackendKind::Firemage if is_tier2 => {}
        BackendKind::Docker
        | BackendKind::Podman
        | BackendKind::Kubernetes
        | BackendKind::Libvirt
        | BackendKind::Firecracker
            if !network.bind_address.is_loopback() => {}
        _ => {
            return Err(orch_driver::DriverError::from(RuntimeError::Unsupported(
                "policy proxy on this runtime backend",
            ))
            .into());
        }
    }
    let mut caps = BTreeSet::from([
        RuntimeCapability::HttpPolicy,
        RuntimeCapability::DnsPolicy,
        RuntimeCapability::EgressTelemetry,
    ]);
    if is_tier2 {
        caps.insert(RuntimeCapability::GatehouseEgressTunnel);
        caps.insert(RuntimeCapability::EgressCredentialInjection);
        if network.config.gatehouse_session_ca_pem.is_some()
            || network.config.policy.tls == TlsInspection::Intercept
        {
            caps.insert(RuntimeCapability::TlsInterception);
        }
    } else {
        let needs_tls = network.config.policy.tls == TlsInspection::Intercept
            || network.config.policy.rules.iter().any(|r| {
                r.enabled
                    && matches!(
                        r.action,
                        gatehouse_wire::EgressAction::InterceptAndInject { .. }
                    )
            });
        if needs_tls {
            if !network.is_tls_interception_enabled {
                return Err(CoreError::Unauthorized(
                    "TLS interception is not enabled on this orchestrator",
                ));
            }
            caps.insert(RuntimeCapability::TlsInterception);
        }
        if network
            .egress
            .as_ref()
            .is_some_and(|e| e.is_egress_injection_enabled)
        {
            caps.insert(RuntimeCapability::EgressCredentialInjection);
        }
    }
    if network.config.policy.socks5_enabled {
        caps.insert(RuntimeCapability::Socks5Proxy);
    }
    if network
        .config
        .policy
        .rules
        .iter()
        .any(|r| r.enabled && r.matcher.protocol == gatehouse_wire::ServiceProtocol::GitSsh)
        && orch_network::is_ssh_socket_reachable(kind)
    {
        caps.insert(RuntimeCapability::GitSshProxy);
    }
    Ok(caps)
}

fn backend_kind(execution: &ExecutionTarget) -> BackendKind {
    match execution {
        ExecutionTarget::Firemage => BackendKind::Firemage,
        ExecutionTarget::Firecracker { .. } => BackendKind::Firecracker,
        ExecutionTarget::Local { .. } => BackendKind::Local,
        ExecutionTarget::Docker { .. } => BackendKind::Docker,
        ExecutionTarget::Podman { .. } => BackendKind::Podman,
        ExecutionTarget::Kubernetes { .. } => BackendKind::Kubernetes,
        ExecutionTarget::Libvirt { .. } => BackendKind::Libvirt,
        ExecutionTarget::Bwrap => BackendKind::Bwrap,
    }
}
