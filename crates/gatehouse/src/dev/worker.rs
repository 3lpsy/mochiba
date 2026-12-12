use super::{config::Error, setup::Setup};
use mochiba_enrollment::{EnrollmentService as _, MintEnrollment};
use mochiba_state::{Gatehouse, Principal};
use orch_control::{
    ControlLoop, ControlLoopConfig, EnrollmentOptions, Heartbeat, IdentityConnector,
    RemoteCredentialBroker, SpoolIdentity,
};
use std::{path::Path, sync::Arc, time::Duration};

#[allow(clippy::too_many_arguments)]
pub(super) async fn worker(
    server: &Gatehouse,
    admin: &Principal,
    setup: &Setup,
    directory: &Path,
    workspace: &Path,
    endpoint: String,
    trust: String,
    reserved_ports: &[u16],
) -> Result<(ControlLoop, Arc<IdentityConnector>), Error> {
    let identity_directory = directory.join("worker-identity");
    let identity = if let Some(identity) =
        super::rotation::resume(server, admin, setup, directory, &endpoint).await?
    {
        identity
    } else if identity_directory.join("identity.json").is_file() {
        super::recovery::load_or_reenroll(server, admin, setup, directory, &endpoint, &trust)
            .await?
    } else {
        let token = server
            .mint_enrollment(
                admin,
                MintEnrollment {
                    machine_name: "development-worker".into(),
                    profile_id: setup.profile_id,
                    requires_approval: false,
                },
            )
            .await?;
        orch_control::enroll_identity(EnrollmentOptions {
            endpoint: endpoint.clone(),
            trusted_server_ca_pem: trust.clone(),
            machine_name: "development-worker".into(),
            bootstrap_token: gatehouse_identity::EnrollmentToken::parse(token)?,
            identity_directory: identity_directory.clone(),
            timeout: Duration::from_secs(30),
            poll_interval: Duration::from_millis(100),
        })
        .await?
    };
    if identity.endpoint != endpoint
        || identity.identity.binding.profile_id != setup.profile_id
        || identity.server_ca_pem != trust
    {
        return Err("development worker identity differs from configured endpoint/profile".into());
    }
    connect(directory, workspace, reserved_ports)
}

pub(super) fn connect(
    directory: &Path,
    workspace: &Path,
    reserved_ports: &[u16],
) -> Result<(ControlLoop, Arc<IdentityConnector>), Error> {
    let identity_directory = directory.join("worker-identity");
    let identity = orch_control::load_identity(&identity_directory)?;
    let profile_id = identity.identity.binding.profile_id;
    let endpoint = identity.endpoint.clone();
    let config = orch_config::OrchestratorConfig::resolve(&orch_config::ConfigArgs {
        backend: Some(orch_config::BackendSelection::Local),
        data_dir: Some(directory.join("orchestrator")),
        session_home_root: Some(directory.join("sessions")),
        allowed_workspace_roots: Some(vec![workspace.to_path_buf()]),
        max_sessions: Some(8),
        local_current_identity: Some(true),
        local_allow_root: Some(false),
        network_service_tunnels: Some(true),
        ..Default::default()
    })?;
    let backend = gatehouse_orch::build_execution_backend(&config)?;
    let connector = Arc::new(IdentityConnector::new(identity_directory)?);
    let manager = Arc::new(
        gatehouse_orch::build_session_manager_with_backend(
            &config,
            profile_id,
            gatehouse_orch::build_driver_registry(&config)?,
            backend.clone(),
        )?
        .with_reserved_loopback_ports(reserved_ports.iter().copied())
        .with_session_attachments(Arc::new(orch_control::RemoteSessionAttachments::new(
            connector.clone(),
        ))),
    );
    let machine = identity.identity.binding.orchestrator_id.to_string();
    let broker = Arc::new(RemoteCredentialBroker::new(connector.clone()));
    let mut capabilities = backend.capabilities();
    capabilities.extend(config.network_capabilities());
    let runtime_report = gatehouse_orch::build_runtime_report(&config, &capabilities);
    let network_config = gatehouse_orch::build_control_network_config(&config)?;
    let mut control = ControlLoop::new(
        connector.clone(),
        manager,
        ControlLoopConfig {
            heartbeat: Heartbeat {
                runtime_backend: Some(backend.kind()),
                runtime_report: Some(runtime_report),
                workspace_git_origins: config.workspace_git_origins.clone(),
                is_workspace_git_credentials_available: true,
                is_workspace_git_ssh_known_hosts_available: config
                    .workspace_git_ssh_known_hosts_file
                    .is_some(),
                supports_staged_git_workspaces: true,
                shared_storage_roots: config
                    .shared_storage_roots
                    .iter()
                    .filter_map(|(id, path)| {
                        std::fs::canonicalize(path)
                            .ok()
                            .and_then(|p| p.to_str().map(|s| (id.clone(), s.to_owned())))
                    })
                    .collect(),
                orchestrator_id: machine.clone(),
                version: env!("CARGO_PKG_VERSION").into(),
                capabilities,
                acp_agents: config.acp.descriptors(),
                capacity: 8,
            },
            heartbeat_interval: Duration::from_secs(2),
            reconnect_delay: Duration::from_secs(1),
            max_pending_events: 1024,
            max_pending_bytes: 16 * 1024 * 1024,
        },
    )?
    .with_spool(
        directory.join("control"),
        SpoolIdentity {
            orchestrator_id: machine,
            profile_id,
            endpoint,
        },
    )?
    .with_identity_egress_tunnel(connector.clone())
    .with_credential_broker(broker.clone())
    .with_auth_refresher(broker)
    .with_workspace_artifacts(Arc::new(orch_control::RemoteWorkspaceArtifacts::new(
        connector.clone(),
    )))
    .with_workspace_credentials(Arc::new(orch_control::RemoteWorkspaceArtifacts::new(
        connector.clone(),
    )))
    .with_asset_source(Arc::new(orch_control::RemoteAssetSourceFactory::new(
        connector.clone(),
    )))
    .with_session_attachments(Arc::new(orch_control::RemoteSessionAttachments::new(
        connector.clone(),
    )));
    if let Some(network) = network_config {
        control = control.with_network_config(network);
    }
    Ok((control, connector))
}
