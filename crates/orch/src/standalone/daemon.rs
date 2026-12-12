use crate::{
    OrchestratorError, build_and_verify_execution_backend, build_driver_registry,
    build_runtime_report, build_session_manager_with_backend,
};
use gatehouse_cli::DaemonArgs;
use gatehouse_wire::EnsureValid;
use orch_config::OrchestratorConfig;
use orch_control::{
    ControlConnector, ControlLoop, ControlLoopConfig, ControlNetworkConfig, GrpcConnector,
    Heartbeat, IdentityConnector, RemoteCredentialBroker, SpoolIdentity, TlsConfig, load_identity,
};
use orch_runtime::SecretString;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

pub(super) async fn run_daemon(
    config: &OrchestratorConfig,
    args: DaemonArgs,
) -> Result<(), OrchestratorError> {
    let stop_signal = super::signal::StopSignal::new()
        .map_err(|_| invalid("could not install stop signal handlers"))?;
    let conn = connection(args)?;
    // Build and verify the execution backend once so heartbeats and sessions share one instance.
    let backend = build_and_verify_execution_backend(config).await?;
    let drivers = build_driver_registry(config)?;
    let mut manager = build_session_manager_with_backend(
        config,
        conn.scope.profile_id,
        drivers,
        Arc::clone(&backend),
    )?;
    if let Some(identity) = &conn.renewable {
        manager = manager.with_session_attachments(Arc::new(
            orch_control::RemoteSessionAttachments::new(identity.clone()),
        ));
    }
    let manager = Arc::new(manager);
    let control = build_control_loop(
        config,
        backend.as_ref(),
        conn.connector,
        manager,
        conn.scope,
        conn.renewable.as_ref(),
        conn.static_grpc.as_ref(),
    )?;
    let renewable = conn.renewable;
    let (stop, shutdown) = tokio::sync::watch::channel(false);
    let renewal_stop = stop.clone();
    let renewal_shutdown = shutdown.clone();
    let renewal = tokio::spawn(async move {
        if let Some(identity) = renewable {
            let result = identity.renew_until_shutdown(renewal_shutdown).await;
            let _ = renewal_stop.send(true);
            result
        } else {
            Ok(())
        }
    });
    let signal = tokio::spawn(async move {
        stop_signal.wait().await;
        let _ = stop.send(true);
    });
    let result = control
        .run(shutdown)
        .await
        .map_err(|error| invalid(&error.to_string()));
    signal.abort();
    let _ = signal.await;
    if renewal.is_finished() {
        renewal
            .await
            .map_err(|_| invalid("certificate renewal task failed"))?
            .map_err(|error| invalid(&error.to_string()))?;
    } else {
        renewal.abort();
        let _ = renewal.await;
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn build_control_loop(
    config: &OrchestratorConfig,
    backend: &dyn orch_runtime::ExecutionBackend,
    connector: Arc<dyn ControlConnector>,
    manager: Arc<orch_core::SessionManager>,
    scope: SpoolIdentity,
    renewable: Option<&Arc<IdentityConnector>>,
    static_grpc: Option<&Arc<GrpcConnector>>,
) -> Result<ControlLoop, OrchestratorError> {
    let shared_storage_roots = config
        .shared_storage_roots
        .iter()
        .map(|(id, path)| {
            let resolved = std::fs::canonicalize(path).map_err(|_| {
                invalid("shared storage root must exist and be accessible on this host")
            })?;
            let text = resolved
                .to_str()
                .ok_or_else(|| invalid("shared storage root must be valid UTF-8"))?;
            Ok((id.clone(), text.to_owned()))
        })
        .collect::<Result<std::collections::BTreeMap<_, _>, OrchestratorError>>()?;
    let mut capabilities = backend.capabilities();
    capabilities.extend(config.network_capabilities());
    let runtime_report = build_runtime_report(config, &capabilities);
    let configuration = ControlLoopConfig {
        heartbeat: Heartbeat {
            runtime_backend: Some(backend.kind()),
            runtime_report: Some(runtime_report),
            workspace_git_origins: config.workspace_git_origins.clone(),
            is_workspace_git_credentials_available: renewable.is_some(),
            is_workspace_git_ssh_known_hosts_available: config
                .workspace_git_ssh_known_hosts_file
                .is_some(),
            supports_staged_git_workspaces: true,
            shared_storage_roots,
            orchestrator_id: scope.orchestrator_id.clone(),
            version: env!("CARGO_PKG_VERSION").into(),
            capabilities,
            acp_agents: config.acp.descriptors(),
            capacity: u32::try_from(config.max_sessions)
                .map_err(|_| invalid("session capacity exceeds protocol limit"))?,
        },
        heartbeat_interval: Duration::from_secs(10),
        reconnect_delay: Duration::from_secs(2),
        max_pending_events: 1024,
        max_pending_bytes: 16 * 1024 * 1024,
    };
    let mut control = ControlLoop::new(connector, manager, configuration)
        .and_then(|control| control.with_spool(config.data_dir.join("control"), scope))
        .map_err(|error| invalid(&error.to_string()))?
        .with_agent_tools_config(orch_control::AgentToolsControlConfig {
            endpoint: config.agent_tools_endpoint.clone(),
            ca_file: config.agent_tools_ca_file.clone(),
            bridge_executable: config.mcp_bridge_executable.clone(),
        });
    if let Some(network) = build_control_network_config(config)? {
        control = control.with_network_config(network);
    }
    // Static-cert mode leaves renewable None, so asset_source/broker stay None and fail closed.
    if let Some(identity) = renewable {
        let broker = Arc::new(RemoteCredentialBroker::new(identity.clone()));
        control = control
            .with_identity_egress_tunnel(identity.clone())
            .with_credential_broker(broker.clone())
            .with_auth_refresher(broker)
            .with_agent_tool_broker(Arc::new(orch_control::RemoteAgentToolBroker::new(
                identity.clone(),
            )))
            .with_workspace_artifacts(Arc::new(orch_control::RemoteWorkspaceArtifacts::new(
                identity.clone(),
            )))
            .with_workspace_credentials(Arc::new(orch_control::RemoteWorkspaceArtifacts::new(
                identity.clone(),
            )))
            .with_asset_source(Arc::new(orch_control::RemoteAssetSourceFactory::new(
                identity.clone(),
            )))
            .with_session_attachments(Arc::new(orch_control::RemoteSessionAttachments::new(
                identity.clone(),
            )));
    } else if let Some(grpc) = static_grpc {
        control = control.with_grpc_egress_tunnel(grpc.clone());
    }
    Ok(control)
}

struct DaemonConnection {
    connector: Arc<dyn ControlConnector>,
    scope: SpoolIdentity,
    renewable: Option<Arc<IdentityConnector>>,
    static_grpc: Option<Arc<GrpcConnector>>,
}

fn connection(args: DaemonArgs) -> Result<DaemonConnection, OrchestratorError> {
    if let Some(directory) = args.identity_dir {
        let identity = load_identity(&directory).map_err(|error| invalid(&error.to_string()))?;
        let connector = Arc::new(
            IdentityConnector::new(directory).map_err(|error| invalid(&error.to_string()))?,
        );
        let scope = SpoolIdentity {
            orchestrator_id: identity.identity.binding.orchestrator_id.to_string(),
            profile_id: identity.identity.binding.profile_id,
            endpoint: identity.endpoint,
        };
        return Ok(DaemonConnection {
            connector: connector.clone(),
            scope,
            renewable: Some(connector),
            static_grpc: None,
        });
    }
    let profile_id = args
        .profile_id
        .ok_or_else(|| invalid("profile ID required"))?;
    profile_id
        .ensure_valid()
        .map_err(|_| invalid("invalid profile identifier"))?;
    let endpoint = args.endpoint.ok_or_else(|| invalid("endpoint required"))?;
    let scope = SpoolIdentity {
        orchestrator_id: args
            .orchestrator_id
            .ok_or_else(|| invalid("orchestrator ID required"))?,
        profile_id,
        endpoint: endpoint.clone(),
    };
    let tls = TlsConfig {
        endpoint,
        server_ca_pem: read_certificate(
            &args
                .server_ca
                .ok_or_else(|| invalid("server CA required"))?,
        )?,
        client_certificate_pem: read_certificate(
            &args
                .client_certificate
                .ok_or_else(|| invalid("client certificate required"))?,
        )?,
        client_private_key_pem: SecretString::new(
            String::from_utf8(read_certificate(
                &args
                    .client_key
                    .ok_or_else(|| invalid("client key required"))?,
            )?)
            .map_err(|_| invalid("client key must be PEM"))?,
        ),
    };
    let grpc = Arc::new(GrpcConnector::new(tls).map_err(|error| invalid(&error.to_string()))?);
    Ok(DaemonConnection {
        connector: grpc.clone(),
        scope,
        renewable: None,
        static_grpc: Some(grpc),
    })
}

pub(super) fn read_certificate(path: &Path) -> Result<Vec<u8>, OrchestratorError> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|_| invalid("could not read TLS material"))?;
    if !file
        .metadata()
        .map_err(|_| invalid("could not inspect TLS material"))?
        .is_file()
    {
        return Err(invalid("TLS material must be a regular file"));
    }
    let mut bytes = Vec::new();
    file.take(65_537)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid("could not read TLS material"))?;
    if bytes.is_empty() || bytes.len() > 65_536 {
        return Err(invalid("TLS material exceeds size limit"));
    }
    Ok(bytes)
}
/// Builds validated control-loop network proxy config when `[network]` or Gatehouse tunnel is enabled.
pub fn build_control_network_config(
    config: &OrchestratorConfig,
) -> Result<Option<ControlNetworkConfig>, OrchestratorError> {
    if !config.network.is_enabled && !config.network.gatehouse_egress_tunnel {
        return Ok(None);
    }
    let upstream_ca_pems = config
        .network
        .upstream_ca_files
        .iter()
        .map(|path| read_certificate(path))
        .collect::<Result<Vec<_>, _>>()?;
    orch_network::parse_upstream_roots(&upstream_ca_pems)
        .map_err(|_| invalid("upstream CA file is not valid PEM"))?;
    Ok(Some(ControlNetworkConfig {
        bind_address: config.network.bind_address,
        prompt_timeout: config.network.prompt_timeout,
        is_tls_interception_enabled: config.network.is_tls_interception_enabled,
        is_service_tunnels_enabled: config.network.is_service_tunnels_enabled,
        upstream_ca_pems,
        resolver: Arc::new(orch_network::SystemResolver),
        dns_servers: config.network.dns_servers.clone(),
        is_cluster_dns_allowed: config.kubernetes.is_network_policy_cluster_dns_allowed,
    }))
}

fn invalid(message: &str) -> OrchestratorError {
    OrchestratorError::Standalone(message.into())
}
