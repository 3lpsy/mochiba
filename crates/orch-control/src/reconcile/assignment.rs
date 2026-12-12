use super::fingerprint::{assignment_fingerprint, wire_fingerprint};
use super::model::ControlLoop;
use super::state::ReplayState;
use crate::{AssignmentFailure, ClientMessage, ControlError, ServerMessage};
use gatehouse_wire::SessionId;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;
use tokio::task::JoinSet;

impl ControlLoop {
    pub(super) async fn dispatch(
        &self,
        message: ServerMessage,
        events: &mpsc::Sender<super::driver::WorkerEvent>,
        egress_telemetry: &mpsc::Sender<mochiba_egress_engine::EgressTrafficBatchPayload>,
        tasks: &mut JoinSet<()>,
        state: &mut ReplayState,
    ) -> Result<ClientMessage, ControlError> {
        let (sequence, expires) = assignment_bounds(&message)?;
        let fingerprint = assignment_fingerprint(&message)?;
        if let Some((prior, is_success)) = state.receipts.get(&sequence) {
            if prior != &fingerprint && prior != &wire_fingerprint(&message)? {
                return Err(ControlError::Invalid);
            }
            if let ServerMessage::Filesystem { request, .. } = &message {
                return Ok(state.filesystem_receipts.get(&sequence).cloned().unwrap_or(
                    ClientMessage::FilesystemResult {
                        sequence,
                        request_id: request.request_id,
                        outcome: crate::FilesystemOutcome::Failed {
                            reason: crate::FilesystemFailure::Indeterminate,
                        },
                    },
                ));
            }
            return Ok(ClientMessage::AssignmentResult {
                sequence,
                is_success: *is_success,
                failure: state.failures.get(&sequence).copied(),
            });
        }
        if sequence
            != state
                .assignments
                .checked_add(1)
                .ok_or(ControlError::Invalid)?
        {
            return Err(ControlError::Invalid);
        }
        if let (Some(spool), ServerMessage::Start { envelope, .. }) = (&self.spool, &message) {
            spool.ensure_profile(envelope.request.profile_id)?;
        }
        state.intent = Some((sequence, fingerprint));
        state.persist()?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| ControlError::Invalid)?
            .as_secs();
        if let ServerMessage::Filesystem {
            request,
            traceparent,
            ..
        } = message
        {
            return gatehouse_trace_context::in_remote_context(
                traceparent.as_deref(),
                self.dispatch_filesystem(sequence, fingerprint, request, now >= expires, state),
            )
            .await;
        }
        let failure = if now >= expires {
            Some(AssignmentFailure::Expired)
        } else {
            // The orchestrator's units join the trace of the request that queued this work.
            let parent = match &message {
                ServerMessage::Start { traceparent, .. }
                | ServerMessage::Command { traceparent, .. } => traceparent.clone(),
                _ => None,
            };
            gatehouse_trace_context::in_remote_context(
                parent.as_deref(),
                self.dispatch_live_assignment(sequence, message, events, egress_telemetry, tasks),
            )
            .await?
        };
        let is_success = failure.is_none();
        state.record_result(sequence, fingerprint, failure)?;
        Ok(ClientMessage::AssignmentResult {
            sequence,
            is_success,
            failure,
        })
    }

    async fn dispatch_live_assignment(
        &self,
        sequence: u64,
        message: ServerMessage,
        events: &mpsc::Sender<super::driver::WorkerEvent>,
        egress_telemetry: &mpsc::Sender<mochiba_egress_engine::EgressTrafficBatchPayload>,
        tasks: &mut JoinSet<()>,
    ) -> Result<Option<AssignmentFailure>, ControlError> {
        Ok(match message {
            ServerMessage::SessionLifecycle {
                actor_id,
                session_id,
                is_suspended,
                ..
            } => self
                .manager
                .set_session_suspended(actor_id, session_id, is_suspended)
                .await
                .err()
                .map(|error| AssignmentFailure::from_core(&error)),
            ServerMessage::Start {
                envelope,
                credentials,
                remote_assets,
                workspace_from,
                workspace,
                network,
                agent_tools,
                external_mcp_servers,
                ..
            } => {
                self.start_assignment(
                    *envelope,
                    credentials,
                    remote_assets,
                    workspace_from,
                    workspace,
                    network.map(|config| *config),
                    agent_tools,
                    external_mcp_servers,
                    events,
                    egress_telemetry,
                    tasks,
                )
                .await?
            }
            ServerMessage::Command { envelope, .. } => self
                .manager
                .send_command(envelope)
                .await
                .err()
                .map(|error| command_failure(sequence, &error)),
            _ => Some(AssignmentFailure::Failed),
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn start_assignment(
        &self,
        envelope: gatehouse_wire::StartSessionEnvelope,
        credentials: Vec<gatehouse_wire::CredentialLease>,
        remote_assets: Vec<gatehouse_wire::RemoteAssetDescriptor>,
        workspace_from: Option<SessionId>,
        workspace: Option<gatehouse_wire::WorkspaceBinding>,
        network: Option<gatehouse_wire::SessionNetworkConfig>,
        agent_tools_grant: Option<gatehouse_wire::AgentToolsLaunchGrant>,
        external_mcp_servers: Vec<gatehouse_wire::ExternalMcpLaunchDescriptor>,
        events: &mpsc::Sender<super::driver::WorkerEvent>,
        egress_telemetry: &mpsc::Sender<mochiba_egress_engine::EgressTrafficBatchPayload>,
        tasks: &mut JoinSet<()>,
    ) -> Result<Option<AssignmentFailure>, ControlError> {
        let actor = envelope.actor_id;
        let session = envelope.request.session_id;
        let scope = orch_secrets::SessionCredentialScope {
            actor_id: envelope.actor_id,
            session_id: envelope.request.session_id,
            orchestrator_id: self.config.heartbeat.orchestrator_id.clone(),
            profile_id: envelope.request.profile_id,
            harness: envelope.request.harness,
        };
        let session_remote_assets =
            match self.resolve_session_remote_assets(session, &scope, remote_assets) {
                Ok(remote) => remote,
                Err(failure) => return Ok(Some(failure)),
            };
        let session_network =
            match self.resolve_session_network(session, &scope, network, egress_telemetry) {
                Ok(session_network) => session_network,
                Err(failure) => return Ok(Some(failure)),
            };
        let agent_tools = match crate::agent_tools::build_agent_tools_provider(
            session,
            agent_tools_grant,
            self.agent_tool_broker.clone(),
            &self.agent_tools_config,
        ) {
            Ok(provider) => provider,
            Err(failure) => return Ok(Some(failure)),
        };
        let session_external_mcp =
            match self.resolve_session_external_mcp(session, &scope, external_mcp_servers) {
                Ok(external) => external,
                Err(failure) => return Ok(Some(failure)),
            };
        let session_credentials =
            match self.resolve_session_credentials(session, scope, credentials) {
                Ok(creds) => creds,
                Err(failure) => return Ok(Some(failure)),
            };
        let start = self
            .manager
            .start_with_services(
                envelope,
                orch_core::SessionServices {
                    workspace_from,
                    workspace,
                    workspace_artifacts: self.workspace_artifacts.clone(),
                    workspace_credentials: self.workspace_credentials.clone(),
                    session_attachments: self.session_attachments.clone(),
                    credentials: session_credentials,
                    remote_assets: session_remote_assets,
                    proxy: None,
                    network: session_network,
                    agent_tools,
                    external_mcp: session_external_mcp,
                },
            )
            .await;
        Ok(match start {
            Ok(outcome) => {
                if !outcome.is_replayed {
                    self.read_events(actor, session, events.clone(), tasks);
                }
                None
            }
            Err(error) => {
                tracing::warn!(session_id = %session, reason = error.reason(), "session start failed");
                Some(AssignmentFailure::from_core(&error))
            }
        })
    }

    fn resolve_session_remote_assets(
        &self,
        session: SessionId,
        scope: &orch_secrets::SessionCredentialScope,
        remote_assets: Vec<gatehouse_wire::RemoteAssetDescriptor>,
    ) -> Result<Option<orch_core::SessionRemoteAssets>, AssignmentFailure> {
        if remote_assets.is_empty() {
            return Ok(None);
        }
        let Some(factory) = self.asset_source.as_ref() else {
            tracing::warn!(session_id = %session, reason = "asset_source_unavailable", "session start failed");
            return Err(AssignmentFailure::AssetDelivery);
        };
        if remote_assets.iter().any(|item| item.credential.is_some())
            && self.credential_broker.is_none()
        {
            tracing::warn!(session_id = %session, reason = "credential_broker_unavailable", "session start failed");
            return Err(AssignmentFailure::CredentialAccess);
        }
        let assets = remote_assets
            .into_iter()
            .map(|descriptor| orch_assets::RemoteAsset {
                kind: descriptor.kind,
                placement: descriptor.placement,
                target: descriptor.target,
                sha256: descriptor.sha256,
                source_id: descriptor.source_id,
                revision: descriptor.revision,
                locator: descriptor.locator,
                is_approved: descriptor.is_approved,
                credential: descriptor.credential,
            })
            .collect();
        Ok(Some(orch_core::SessionRemoteAssets {
            source: factory.for_session(session),
            broker: self.credential_broker.clone(),
            scope: scope.clone(),
            assets,
        }))
    }

    fn resolve_session_external_mcp(
        &self,
        session: SessionId,
        scope: &orch_secrets::SessionCredentialScope,
        descriptors: Vec<gatehouse_wire::ExternalMcpLaunchDescriptor>,
    ) -> Result<Option<orch_core::SessionExternalMcp>, AssignmentFailure> {
        if descriptors.is_empty() {
            return Ok(None);
        }
        let needs_broker = descriptors
            .iter()
            .any(|desc| !desc.env_leases.is_empty() || !desc.header_leases.is_empty());
        if needs_broker && self.credential_broker.is_none() {
            tracing::warn!(session_id = %session, reason = "credential_broker_unavailable", "session start failed");
            return Err(AssignmentFailure::CredentialAccess);
        }
        let bridge_executable = self
            .agent_tools_config
            .bridge_executable
            .as_ref()
            .and_then(|path| path.to_str().map(ToOwned::to_owned));
        Ok(Some(orch_core::SessionExternalMcp {
            broker: self.credential_broker.clone(),
            scope: scope.clone(),
            descriptors,
            bridge_executable,
        }))
    }

    fn resolve_session_credentials(
        &self,
        session: SessionId,
        scope: orch_secrets::SessionCredentialScope,
        credentials: Vec<gatehouse_wire::CredentialLease>,
    ) -> Result<Option<orch_core::SessionCredentials>, AssignmentFailure> {
        if credentials.is_empty() {
            return Ok(None);
        }
        let Some(broker) = self.credential_broker.clone() else {
            tracing::warn!(session_id = %session, reason = "credential_broker_unavailable", "session start failed");
            return Err(AssignmentFailure::CredentialAccess);
        };
        let Ok(secrets) = orch_secrets::SessionSecrets::new(scope, credentials) else {
            tracing::warn!(session_id = %session, reason = "credential_scope_invalid", "session start failed");
            return Err(AssignmentFailure::CredentialAccess);
        };
        Ok(Some(orch_core::SessionCredentials {
            broker,
            refresher: self.auth_refresher.clone(),
            secrets,
        }))
    }

    fn resolve_session_network(
        &self,
        session: SessionId,
        scope: &orch_secrets::SessionCredentialScope,
        network: Option<gatehouse_wire::SessionNetworkConfig>,
        egress_telemetry: &mpsc::Sender<mochiba_egress_engine::EgressTrafficBatchPayload>,
    ) -> Result<Option<orch_core::SessionNetwork>, AssignmentFailure> {
        let Some(config) = network else {
            return Ok(None);
        };
        let Some(local) = &self.network else {
            tracing::warn!(session_id = %session, reason = "network_policy_unconfigured", "session start rejected");
            return Err(AssignmentFailure::Denied);
        };
        let caps = &self.config.heartbeat.capabilities;
        let has_base = caps.contains(&gatehouse_wire::RuntimeCapability::HttpPolicy)
            && caps.contains(&gatehouse_wire::RuntimeCapability::DnsPolicy);
        let is_tier2 = config.placement == gatehouse_wire::EgressPlacement::Gatehouse;
        let is_gatehouse_tunnel_enabled =
            caps.contains(&gatehouse_wire::RuntimeCapability::GatehouseEgressTunnel);
        let is_egress_injection_enabled =
            caps.contains(&gatehouse_wire::RuntimeCapability::EgressCredentialInjection);
        let is_git_ssh_proxy_enabled =
            caps.contains(&gatehouse_wire::RuntimeCapability::GitSshProxy);
        let is_socks5_proxy_enabled =
            caps.contains(&gatehouse_wire::RuntimeCapability::Socks5Proxy);

        let needs_tls = config.policy.is_tls_interception_required();
        let has_tls = is_tier2
            || !needs_tls
            || (local.is_tls_interception_enabled
                && caps.contains(&gatehouse_wire::RuntimeCapability::TlsInterception));
        let needs_injection = !config.egress_bindings.is_empty()
            || config.policy.rules.iter().any(|r| {
                r.enabled
                    && matches!(
                        r.action,
                        gatehouse_wire::EgressAction::InterceptAndInject { .. }
                    )
            });
        let has_injection = is_tier2 || !needs_injection || is_egress_injection_enabled;
        let has_tier2 =
            !is_tier2 || (is_gatehouse_tunnel_enabled && self.egress_tunnel_connector.is_some());
        let has_socks5 = !config.policy.socks5_enabled || is_socks5_proxy_enabled;
        let has_git_ssh =
            !config.policy.rules.iter().any(|r| {
                r.enabled && r.matcher.protocol == gatehouse_wire::ServiceProtocol::GitSsh
            }) || is_git_ssh_proxy_enabled;
        let has_orch_grants = config
            .grants
            .iter()
            .any(|g| g.route == gatehouse_wire::TunnelRoute::Orchestrator);
        let has_gh_grants = config
            .grants
            .iter()
            .any(|g| g.route == gatehouse_wire::TunnelRoute::Gatehouse);
        let has_tunnels = (!has_orch_grants
            || (local.is_service_tunnels_enabled
                && caps.contains(&gatehouse_wire::RuntimeCapability::ServiceTunnels)))
            && (!has_gh_grants
                || (is_tier2
                    && is_gatehouse_tunnel_enabled
                    && self.egress_tunnel_connector.is_some()));
        if !has_base
            || !has_tls
            || !has_injection
            || !has_tier2
            || !has_socks5
            || !has_git_ssh
            || !has_tunnels
        {
            tracing::warn!(session_id = %session, reason = "network_policy_capability_missing", "session start rejected");
            return Err(AssignmentFailure::Denied);
        }
        let tunnel_transport: Option<
            std::sync::Arc<dyn mochiba_egress_engine::EgressTunnelTransport>,
        > = self.egress_tunnel_connector.as_ref().map(|c| {
            std::sync::Arc::new(crate::grpc::ControlTunnelTransport::new(
                std::sync::Arc::clone(c),
            )) as std::sync::Arc<dyn mochiba_egress_engine::EgressTunnelTransport>
        });
        Ok(Some(orch_core::SessionNetwork {
            config,
            bind_address: local.bind_address,
            prompt_timeout: local.prompt_timeout,
            resolver: std::sync::Arc::clone(&local.resolver),
            upstream_ca_pems: local.upstream_ca_pems.clone(),
            is_tls_interception_enabled: local.is_tls_interception_enabled,
            is_service_tunnels_enabled: local.is_service_tunnels_enabled,
            dns_servers: local.dns_servers.clone(),
            is_cluster_dns_allowed: local.is_cluster_dns_allowed,
            egress: Some(orch_core::SessionEgressRuntime {
                is_gatehouse_tunnel_enabled,
                is_egress_injection_enabled,
                is_git_ssh_proxy_enabled,
                is_socks5_proxy_enabled,
                tunnel_transport,
                credential_broker: self.credential_broker.clone(),
                credential_scope: Some(scope.clone()),
                telemetry_tx: Some(egress_telemetry.clone()),
            }),
        }))
    }
}

fn assignment_bounds(message: &ServerMessage) -> Result<(u64, u64), ControlError> {
    match message {
        ServerMessage::Start {
            sequence,
            expires_at_unix_seconds,
            ..
        }
        | ServerMessage::SessionLifecycle {
            sequence,
            expires_at_unix_seconds,
            ..
        }
        | ServerMessage::Filesystem {
            sequence,
            expires_at_unix_seconds,
            ..
        }
        | ServerMessage::Command {
            sequence,
            expires_at_unix_seconds,
            ..
        } => Ok((*sequence, *expires_at_unix_seconds)),
        _ => Err(ControlError::Invalid),
    }
}

fn command_failure(sequence: u64, error: &orch_core::CoreError) -> AssignmentFailure {
    tracing::warn!(
        sequence,
        reason = error.reason(),
        "session command rejected"
    );
    AssignmentFailure::from_core(error)
}
