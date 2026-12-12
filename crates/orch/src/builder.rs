use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use gatehouse_wire::{ApprovalDecision, ApprovalPolicy, ProfileId, SessionAction};
use orch_acp::{AcpAgentSpec, AcpDriver, AcpDriverConfig};
use orch_claude::{ClaudeDriver, ClaudeDriverConfig};
use orch_codex::{CodexDriver, CodexDriverConfig};
use orch_config::{BackendSelection, OrchestratorConfig};
use orch_core::{BackendRegistry, PolicyBuilder, SessionManager};
use orch_driver::DriverRegistry;
use orch_opencode::{OpenCodeConfig, OpenCodeDriver};
use orch_runtime::{BackendKind, ExecutionBackend};

use crate::OrchestratorError;
use crate::backend_builder::build_execution_backend;

pub fn build_driver_registry(
    config: &OrchestratorConfig,
) -> Result<DriverRegistry, OrchestratorError> {
    let mut drivers = DriverRegistry::new();
    if config.harnesses.antigravity.is_enabled {
        drivers.register(Arc::new(orch_antigravity::AntigravityDriver::new(
            config.harnesses.antigravity.executable.clone(),
            config.shutdown_grace,
        )?))?;
    }
    if config.harnesses.codex.is_enabled {
        drivers.register(Arc::new(CodexDriver::from_config(CodexDriverConfig {
            executable: config.harnesses.codex.executable.clone(),
            termination_grace: config.shutdown_grace,
        })?))?;
    }
    if config.harnesses.claude.harness.is_enabled {
        drivers.register(Arc::new(ClaudeDriver::new(ClaudeDriverConfig {
            executable: config.harnesses.claude.harness.executable.clone(),
            max_line_bytes: config.harnesses.claude.max_line_bytes,
            termination_grace: config.shutdown_grace,
        })?))?;
    }
    if config.harnesses.opencode.harness.is_enabled {
        drivers.register(Arc::new(OpenCodeDriver::from_config(OpenCodeConfig {
            executable: config.harnesses.opencode.harness.executable.clone(),
            startup_timeout: config.harnesses.opencode.startup_timeout,
            request_timeout: config.harnesses.opencode.request_timeout,
            termination_grace: config.shutdown_grace,
            container_port: config.harnesses.opencode.container_port,
            max_sse_reconnects: config.harnesses.opencode.max_sse_reconnects,
        })?))?;
    }
    if config.acp.is_any_enabled() {
        let agents: BTreeMap<String, AcpAgentSpec> = config
            .acp
            .enabled_agents()
            .map(|agent| {
                (
                    agent.id.clone(),
                    AcpAgentSpec {
                        id: agent.id.clone(),
                        label: agent.label.clone(),
                        executable: agent.executable.clone(),
                        args: agent.args.clone(),
                        startup_timeout: agent.startup_timeout,
                        add_dir_flag: agent.add_dir_flag.clone(),
                    },
                )
            })
            .collect();
        drivers.register(Arc::new(AcpDriver::new(AcpDriverConfig {
            agents,
            termination_grace: config.shutdown_grace,
        })?))?;
    }
    Ok(drivers)
}

pub fn build_session_manager(
    config: &OrchestratorConfig,
    profile_id: ProfileId,
    drivers: DriverRegistry,
) -> Result<SessionManager, OrchestratorError> {
    build_session_manager_with_backend(
        config,
        profile_id,
        drivers,
        build_execution_backend(config)?,
    )
}

pub fn build_session_manager_with_backend(
    config: &OrchestratorConfig,
    profile_id: ProfileId,
    drivers: DriverRegistry,
    backend: Arc<dyn ExecutionBackend>,
) -> Result<SessionManager, OrchestratorError> {
    let harnesses = config.harnesses.enabled_harnesses(&config.acp);
    let backend_kind = match config.backend {
        BackendSelection::Local => BackendKind::Local,
        BackendSelection::Firemage => BackendKind::Firemage,
        BackendSelection::Firecracker => BackendKind::Firecracker,
        BackendSelection::Docker => BackendKind::Docker,
        BackendSelection::Podman => BackendKind::Podman,
        BackendSelection::Kubernetes => BackendKind::Kubernetes,
        BackendSelection::Libvirt => BackendKind::Libvirt,
        BackendSelection::Bwrap => BackendKind::Bwrap,
    };
    let mut policy = PolicyBuilder::new(config.allowed_workspace_roots.clone())?
        .allowed_harnesses(harnesses)
        .allowed_profiles([profile_id])
        .allowed_backends([backend_kind])
        .allowed_actions([
            SessionAction::Start,
            SessionAction::BrowseFiles,
            SessionAction::CreateFiles,
            SessionAction::WriteFiles,
            SessionAction::DeleteFiles,
            SessionAction::Terminal,
            SessionAction::SendInput,
            SessionAction::Observe,
            SessionAction::RespondApproval,
            SessionAction::Interrupt,
            SessionAction::Terminate,
        ])
        .allowed_approval_policies([
            ApprovalPolicy::Untrusted,
            ApprovalPolicy::OnRequest,
            ApprovalPolicy::OnFailure,
            ApprovalPolicy::Never,
            ApprovalPolicy::Auto,
            ApprovalPolicy::FullAccess,
        ])
        .allowed_approval_decisions([
            ApprovalDecision::AllowOnce,
            ApprovalDecision::AllowSession,
            ApprovalDecision::Deny,
        ])
        .max_sessions(config.max_sessions)
        .allowed_local_uids(config.local.allowed_uids.iter().copied())
        .allowed_local_gids(config.local.allowed_gids.iter().copied())
        .daemon_identity(config.local.is_current_identity_allowed)
        .root_identity(match config.backend {
            BackendSelection::Firemage | BackendSelection::Kubernetes | BackendSelection::Bwrap => {
                false
            }
            BackendSelection::Firecracker => config.firecracker.is_root_allowed,
            BackendSelection::Local => config.local.is_root_allowed,
            BackendSelection::Docker | BackendSelection::Podman => {
                config.container().is_root_allowed
            }
            BackendSelection::Libvirt => config.libvirt.is_root_allowed,
        });
    let images: BTreeSet<String> = config.harnesses.allowed_images_for_backend(config);
    policy = policy
        .allowed_images(images)
        .workspace_git_origins(&config.workspace_git_origins)?
        .shared_storage_roots(&config.shared_storage_roots)?;
    if let Some(ca_file) = &config.workspace_git_ca_file {
        policy = policy.workspace_git_ca_file(ca_file)?;
    }
    if let Some(known_hosts_file) = &config.workspace_git_ssh_known_hosts_file {
        policy = policy.workspace_git_ssh_known_hosts_file(known_hosts_file)?;
    }
    let policy = policy.build()?;

    let mut backends = BackendRegistry::new();
    backends.register(backend)?;
    Ok(
        SessionManager::new(policy, drivers, backends, config.session_home_root.clone())?
            .with_service_tunnels(config.network.is_service_tunnels_enabled)
            .with_reserved_loopback_ports(config.network.reserved_loopback_ports.iter().copied()),
    )
}
