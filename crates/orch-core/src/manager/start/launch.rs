use std::sync::Arc;

use gatehouse_wire::StartSessionEnvelope;
use orch_driver::{DriverLaunchContext, HarnessDriver};
use orch_runtime::ExecutionBackend;

use super::publish::{build_managed_session, workspace_controls};
use crate::CoreError;
use crate::manager::services::PreparedServices;
use crate::manager::state::{SessionManager, StartOutcome};
use crate::manager::supervise::SupervisedBackend;
use crate::policy::AuthorizedPaths;

struct StagedBundleGuard(Option<std::path::PathBuf>);

impl Drop for StagedBundleGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

struct LaunchedDriver {
    assets: orch_assets::MaterializedAssets,
    harness_session: Arc<dyn orch_driver::HarnessSession>,
    filesystem: crate::manager::PreparedFilesystem,
    auth_refresh: Option<crate::manager::AuthRefreshState>,
    network: Option<crate::manager::services::PreparedNetwork>,
    proxy_port: Option<u16>,
    mcp_bridge: Option<orch_mcp::SessionBridgeHandle>,
    external_mcp_proxies: Vec<orch_mcp::ExternalMcpProxyHandle>,
}

impl SessionManager {
    #[allow(clippy::too_many_lines)]
    pub(super) async fn launch_reserved(
        &self,
        envelope: StartSessionEnvelope,
        paths: AuthorizedPaths,
        backend: Arc<dyn ExecutionBackend>,
        driver: Arc<dyn HarnessDriver>,
        prepared: PreparedServices,
    ) -> Result<StartOutcome, CoreError> {
        let (checkpoint_rules, git_pool) = workspace_controls(&prepared, self.paths.root());
        let session_attachments = prepared
            .services
            .session_attachments
            .clone()
            .or_else(|| self.session_attachments.clone());
        let staged_workspace = prepared.staged_workspace;
        let services = prepared.services;
        let _staged_bundle_guard = StagedBundleGuard(match &staged_workspace {
            Some(orch_runtime::StagedWorkspaceInput::Bundle { path, .. }) => Some(path.clone()),
            _ => None,
        });
        let session_id = envelope.request.session_id;
        let home = self.paths.home(session_id);
        let mut options = envelope.request.options.clone();
        options.additional_directories = paths.additional_directories;
        let workspace = paths.workspace;
        let latest_turn = Arc::new(std::sync::Mutex::new(None));
        let mut supervised_backend: Option<Arc<SupervisedBackend>> = None;
        let launch = self
            .prepare_and_launch_driver(
                &envelope,
                &workspace,
                &home,
                options,
                backend,
                driver,
                services,
                staged_workspace,
                Arc::clone(&latest_turn),
                &mut supervised_backend,
            )
            .await;

        let launched = match launch {
            Ok(result) => result,
            Err(error) => {
                if let Some(supervised) = supervised_backend {
                    supervised.cleanup_remaining().await;
                }
                self.rollback_failed_start(session_id, envelope.idempotency_key, &home)
                    .await;
                return Err(error);
            }
        };
        let supervised_backend = supervised_backend.ok_or(CoreError::Conflict(
            "supervised backend missing after launch",
        ))?;
        let mut internal_loopback_ports = std::collections::BTreeSet::new();
        if let Some(port) = launched.proxy_port {
            internal_loopback_ports.insert(port);
        }
        let (network_prompts, network_events, service_gateway, egress_policy, egress_secrets) =
            match launched.network {
                Some(net) => {
                    internal_loopback_ports.insert(net.proxy_port);
                    for port in net.extra_internal_ports {
                        internal_loopback_ports.insert(port);
                    }
                    (
                        Some(net.prompts),
                        Some(net.events),
                        net.service_gateway,
                        net.egress_policy,
                        net.egress_secrets,
                    )
                }
                None => (None, None, None, None, None),
            };
        if let Some(addr) = launched
            .mcp_bridge
            .as_ref()
            .and_then(orch_mcp::SessionBridgeHandle::local_addr)
        {
            internal_loopback_ports.insert(addr.port());
        }
        let managed = build_managed_session(
            envelope.request,
            prepared.workspace,
            checkpoint_rules,
            git_pool,
            session_attachments,
            launched.harness_session,
            supervised_backend,
            home,
            launched.assets,
            launched.filesystem,
            workspace,
            launched.auth_refresh,
            latest_turn,
            network_prompts,
            network_events,
            service_gateway,
            egress_policy,
            egress_secrets,
            internal_loopback_ports,
            launched.mcp_bridge,
            launched.external_mcp_proxies,
        );
        self.publish_started_session(Arc::clone(&managed), envelope.idempotency_key)
            .await?;
        managed.mark_network_ready();
        Ok(StartOutcome {
            session_id,
            is_replayed: false,
        })
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    async fn prepare_and_launch_driver(
        &self,
        envelope: &StartSessionEnvelope,
        workspace: &std::path::Path,
        home: &std::path::Path,
        options: gatehouse_wire::HarnessOptions,
        backend: Arc<dyn ExecutionBackend>,
        driver: Arc<dyn HarnessDriver>,
        mut services: crate::manager::SessionServices,
        staged_workspace: Option<orch_runtime::StagedWorkspaceInput>,
        latest_turn: Arc<std::sync::Mutex<Option<gatehouse_wire::TurnId>>>,
        supervised_backend: &mut Option<Arc<SupervisedBackend>>,
    ) -> Result<LaunchedDriver, CoreError> {
        let _staged_bundle_guard = StagedBundleGuard(match &staged_workspace {
            Some(orch_runtime::StagedWorkspaceInput::Bundle { path, .. }) => Some(path.clone()),
            _ => None,
        });
        let session_id = envelope.request.session_id;
        self.ensure_continuation(envelope, services.workspace_from, workspace)
            .await?;
        let filesystem = self
            .prepare_filesystem(&envelope.request, workspace, backend.as_ref())
            .await?;
        let remote_assets = services.remote_assets.take();
        let external_mcp_service = services.external_mcp.take();
        let network_policy = services
            .network
            .as_ref()
            .map(|net| net.config.policy.clone());
        let mut assets = Self::materialize_session_assets(
            envelope,
            remote_assets,
            home,
            workspace,
            services.workspace_from.is_some(),
        )
        .await?;
        let backend_kind = backend.kind();
        let prepared_backend = match services
            .prepare(
                session_id,
                backend,
                home,
                latest_turn,
                self.is_service_tunnels_enabled,
            )
            .await
        {
            Ok(prepared) => prepared,
            Err(error) => {
                assets.cleanup_workspace()?;
                return Err(error);
            }
        };
        if let Some(port) = prepared_backend.proxy_port {
            self.record_starting_port(session_id, port).await;
        }
        if let Some(net) = &prepared_backend.network {
            for &port in &net.extra_internal_ports {
                self.record_starting_port(session_id, port).await;
            }
        }
        if let Err(error) = Self::prepare_home_identity(&envelope.request.execution, home) {
            if let Some(net) = &prepared_backend.network {
                net.prompts.shutdown();
            }
            assets.cleanup_workspace()?;
            return Err(error);
        }
        let (mcp_injection, mut mcp_handle) = match prepared_backend.agent_tools {
            Some(service) => {
                match crate::manager::mcp_bridge::prepare_mcp_bridge(
                    service,
                    envelope,
                    home,
                    backend_kind,
                )
                .await
                {
                    Ok(prepared) => (Some(prepared.injection), prepared.handle),
                    Err(error) => {
                        if let Some(net) = &prepared_backend.network {
                            net.prompts.shutdown();
                        }
                        assets.cleanup_workspace()?;
                        return Err(error);
                    }
                }
            }
            None => (None, None),
        };
        if let Some(addr) = mcp_handle
            .as_ref()
            .and_then(orch_mcp::SessionBridgeHandle::local_addr)
        {
            self.record_starting_port(session_id, addr.port()).await;
        }
        let (external_mcp_injections, mut external_mcp_proxies) = match external_mcp_service {
            Some(service) => {
                match crate::manager::external_mcp::prepare_external_mcp(
                    service,
                    envelope,
                    network_policy.as_ref(),
                    home,
                    backend_kind,
                )
                .await
                {
                    Ok(prepared) => (prepared.injections, prepared.proxies),
                    Err(error) => {
                        if let Some(handle) = mcp_handle.as_mut() {
                            handle.shutdown().await;
                        }
                        if let Some(net) = &prepared_backend.network {
                            net.prompts.shutdown();
                        }
                        assets.cleanup_workspace()?;
                        return Err(error);
                    }
                }
            }
            None => (Vec::new(), Vec::new()),
        };
        let supervised = Arc::new(SupervisedBackend::new(
            prepared_backend.backend,
            self,
            session_id,
        ));
        *supervised_backend = Some(Arc::clone(&supervised));
        let context = DriverLaunchContext {
            session_id,
            harness: envelope.request.harness,
            workspace: workspace.to_path_buf(),
            home: home.to_path_buf(),
            execution: envelope.request.execution.clone(),
            options,
            resume_provider_session_id: None,
            mcp_bridge: mcp_injection,
            staged_workspace,
            external_mcp_servers: external_mcp_injections,
        };
        let harness_session = match driver.launch(supervised, context).await {
            Ok(session) => session,
            Err(error) => {
                crate::manager::external_mcp::shutdown_proxies(&mut external_mcp_proxies).await;
                if let Some(handle) = mcp_handle.as_mut() {
                    handle.shutdown().await;
                }
                if let Some(net) = &prepared_backend.network {
                    net.prompts.shutdown();
                }
                assets.cleanup_workspace()?;
                return Err(error.into());
            }
        };
        if harness_session.harness() != envelope.request.harness
            || harness_session.session_id() != session_id
        {
            crate::manager::external_mcp::shutdown_proxies(&mut external_mcp_proxies).await;
            if let Some(handle) = mcp_handle.as_mut() {
                handle.shutdown().await;
            }
            if let Some(net) = &prepared_backend.network {
                net.prompts.shutdown();
            }
            let termination = harness_session.ensure_terminated().await;
            let workspace_cleanup = assets.cleanup_workspace();
            termination?;
            workspace_cleanup?;
            return Err(CoreError::Conflict(
                "driver returned a session with mismatched identity",
            ));
        }
        Ok(LaunchedDriver {
            assets,
            harness_session,
            filesystem,
            auth_refresh: prepared_backend.auth_refresh,
            network: prepared_backend.network,
            proxy_port: prepared_backend.proxy_port,
            mcp_bridge: mcp_handle,
            external_mcp_proxies,
        })
    }
}
