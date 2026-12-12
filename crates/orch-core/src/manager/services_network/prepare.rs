use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use gatehouse_wire::{
    ActorId, EgressAction, EgressPlacement, InjectionPlacement, SessionId, TunnelRoute, TurnId,
};
use mochiba_egress_engine::{
    BatchingEventSink, EgressEngine, EgressError, EgressEventSink, EgressResolver,
    EgressSessionContext, EgressTunnelForwarder, ForwarderConfig, LocalListenerConfig,
    NullEventSink, SessionCaBundle, collect_git_ssh_targets, compile_policy,
};
use orch_network::{
    CertificateAuthority, EgressBackendOptions, EgressProxyBackend, EgressProxyLease,
    NetworkPromptBroker, PolicyEvaluator, PolicyIsolationOptions, PromptBrokerConfig, Resolver,
    ServiceGateway, is_ssh_socket_reachable,
};
use orch_runtime::{BackendKind, ExecutionBackend};
use tokio::sync::{RwLock, mpsc};

use super::super::egress_secrets::Tier1SecretResolver;
use super::super::services::{PreparedNetwork, SessionNetwork};
use crate::CoreError;

/// Prepares the unified dual-placement `EgressEngine` (Tier 1) or `EgressTunnelForwarder` (Tier 2).
#[allow(clippy::too_many_lines)]
pub(in crate::manager) async fn prepare_network_proxy(
    session_id: SessionId,
    network: SessionNetwork,
    backend: Arc<dyn ExecutionBackend>,
    home: &Path,
    latest_turn: Arc<std::sync::Mutex<Option<TurnId>>>,
    is_manager_service_tunnels_enabled: bool,
    extra_allowed_tcp: Vec<SocketAddr>,
) -> Result<(Arc<dyn ExecutionBackend>, PreparedNetwork), CoreError> {
    let compiled = compile_policy(network.config.policy.clone())
        .map_err(|err| CoreError::Network(orch_network::NetworkError::Invalid(err.to_string())))?;
    let service_gateway = build_service_gateway(&network).await?;
    let prompt_timeout = resolved_prompt_timeout(&network);
    let (events_tx, events_rx) = mpsc::channel(64);
    let (broker, handle) = NetworkPromptBroker::new(PromptBrokerConfig {
        policy_id: network.config.policy.id.clone(),
        policy_revision: network.config.policy.revision,
        policy_label: network.config.policy_label.clone(),
        prompt_timeout,
        events: events_tx,
        latest_turn,
    });

    let egress_rt = network.egress.clone().unwrap_or_default();
    let is_tier2 = network.config.placement == EgressPlacement::Gatehouse;
    let needs_socks5 = compiled.is_socks5_enabled();
    let wants_git_ssh = compiled.is_git_ssh_enabled();
    if wants_git_ssh && !is_ssh_socket_reachable(backend.kind()) {
        return Err(CoreError::Unauthorized(
            "Git SSH proxy is only supported on Local, Docker, Podman, and Bwrap runtimes",
        ));
    }
    let ssh_agent_socket_path = wants_git_ssh.then(|| home.join("ssh").join("agent.sock"));
    let ssh_rules = compiled.git_ssh_rules();
    let mut ssh_target_bindings = collect_git_ssh_targets(&ssh_rules);
    let mut tcp_tunnel_targets: Vec<(String, u16)> = ssh_target_bindings
        .iter()
        .map(|(h, p, _)| (h.clone(), *p))
        .collect();
    // Forward Gatehouse-routed ServiceGrants over Tier 2 EgressTunnel TCP streams.
    if is_tier2 {
        for grant in network
            .config
            .grants
            .iter()
            .filter(|g| g.route == TunnelRoute::Gatehouse)
        {
            let target = (grant.host.clone(), grant.port);
            if !tcp_tunnel_targets.contains(&target) {
                tcp_tunnel_targets.push(target);
            }
        }
    }

    let is_aws_sigv4_active = network.config.policy.rules.iter().any(|r| {
        r.enabled
            && matches!(
                &r.action,
                EgressAction::InterceptAndInject { injections }
                if injections.iter().any(|i| matches!(i.placement, InjectionPlacement::AwsSigV4 { .. }))
            )
    });
    let is_egress_injection_active = !network.config.egress_bindings.is_empty()
        || network
            .config
            .policy
            .rules
            .iter()
            .any(|r| r.enabled && matches!(r.action, EgressAction::InterceptAndInject { .. }));

    let (lease, trust_arg, egress_policy, egress_secrets) = if is_tier2 {
        let transport = egress_rt.tunnel_transport.ok_or(CoreError::Unauthorized(
            "Gatehouse egress tunnel transport unavailable",
        ))?;
        let (outgoing, incoming) = transport.open_tunnel().await.map_err(|err| {
            CoreError::Network(orch_network::NetworkError::Invalid(err.to_string()))
        })?;
        let auth_token = format!("s:{}", random_hex_16()?);
        let forwarder = EgressTunnelForwarder::start_with_ssh_tunnels(
            ForwarderConfig {
                session_id,
                bind_address: network.bind_address,
                socks5_enabled: needs_socks5,
                ssh_agent_socket_path,
                proxy_auth_token: auth_token.clone(),
            },
            tcp_tunnel_targets,
            outgoing,
            incoming,
        )
        .await
        .map_err(|err| CoreError::Network(orch_network::NetworkError::Invalid(err.to_string())))?;

        let trust_arg = match &network.config.gatehouse_session_ca_pem {
            Some(pem) => {
                let path = write_readonly_pem_file(home, pem)?;
                Some((path, pem.clone()))
            }
            None => None,
        };
        (
            EgressProxyLease::Tier2 {
                forwarder,
                auth_token,
            },
            trust_arg,
            None,
            None,
        )
    } else {
        let needs_tls = compiled.is_tls_interception_required();
        let (session_ca, trust_arg) = if needs_tls {
            let ca = Arc::new(SessionCaBundle::generate(session_id).map_err(|err| {
                CoreError::Network(orch_network::NetworkError::Invalid(err.to_string()))
            })?);
            let pem = ca.public_pem().to_owned();
            let path = write_readonly_pem_file(home, &pem)?;
            (Some(ca), Some((path, pem)))
        } else {
            (None, None)
        };
        let policy_lock = Arc::new(RwLock::new(compiled));
        let secret_resolver = Arc::new(Tier1SecretResolver::new(
            session_id,
            &network.config.egress_bindings,
            egress_rt.credential_broker,
            egress_rt.credential_scope,
        ));
        let event_sink: Arc<dyn EgressEventSink> = match egress_rt.telemetry_tx {
            Some(tx) => BatchingEventSink::spawn(session_id, tx),
            None => Arc::new(NullEventSink),
        };
        let engine = Arc::new(EgressEngine::new(
            Arc::clone(&secret_resolver) as Arc<dyn mochiba_egress_engine::SecretResolver>,
            event_sink,
            Some(Arc::new(broker)),
        ));
        let upstream_ca_pems: Vec<String> = network
            .upstream_ca_pems
            .iter()
            .filter_map(|raw| std::str::from_utf8(raw).ok().map(ToOwned::to_owned))
            .chain(network.config.policy.upstream_ca_pems.iter().cloned())
            .collect();
        let ctx = Arc::new(EgressSessionContext {
            session_id,
            policy: Arc::clone(&policy_lock),
            bindings: network.config.egress_bindings.clone(),
            session_ca,
            placement: EgressPlacement::Orchestrator,
            upstream_ca_pems,
            prompt_timeout_seconds: u32::try_from(prompt_timeout.as_secs()).unwrap_or(60),
            policy_label: network.config.policy_label.clone(),
        });
        let username = format!("u{}", random_hex_8()?);
        let password = random_hex_16()?;
        let resolver_adapter: Arc<dyn EgressResolver> =
            Arc::new(OrchResolverAdapter(Arc::clone(&network.resolver)));
        let listeners = engine
            .start_local_listeners(
                ctx,
                LocalListenerConfig {
                    bind_address: network.bind_address,
                    proxy_username: username.clone(),
                    proxy_password: password.clone(),
                    socks5_enabled: needs_socks5,
                    ssh_agent_socket_path,
                    ssh_tcp_targets: tcp_tunnel_targets,
                },
                Some(resolver_adapter),
                None,
            )
            .await
            .map_err(|err| {
                CoreError::Network(orch_network::NetworkError::Invalid(err.to_string()))
            })?;
        (
            EgressProxyLease::Tier1 {
                listeners,
                username,
                password,
            },
            trust_arg,
            Some(policy_lock),
            Some(secret_resolver),
        )
    };

    let assigned_tunnels = lease.ssh_tunnel_addrs();
    let mut git_ssh_bindings = Vec::with_capacity(ssh_target_bindings.len());
    for (idx, (_, _, mut b)) in ssh_target_bindings.drain(..).enumerate() {
        if let Some((_, _, addr)) = assigned_tunnels.get(idx) {
            b.local_tunnel_addr = *addr;
            git_ssh_bindings.push(b);
        }
    }

    let proxy_port = lease.http_addr().port();
    let mut extra_internal_ports = Vec::new();
    if let Some(socks) = lease.socks5_addr() {
        extra_internal_ports.push(socks.port());
    }
    for (_, _, addr) in lease.ssh_tunnel_addrs() {
        extra_internal_ports.push(addr.port());
    }

    let session_key = format!("gh-{}", session_id.to_string().replace('-', ""));
    let is_local = backend.kind() == BackendKind::Local;
    let trust_ref = trust_arg
        .as_ref()
        .map(|(p, pem)| (p.as_path(), pem.clone()));
    let wrapped = EgressProxyBackend::new(
        backend,
        lease,
        home,
        trust_ref,
        EgressBackendOptions {
            isolation: PolicyIsolationOptions {
                session_key: Some(session_key),
                dns_servers: network.dns_servers,
                is_cluster_dns_allowed: network.is_cluster_dns_allowed,
                extra_allowed_tcp,
            },
            bindings: network.config.egress_bindings,
            git_ssh_bindings,
            is_aws_sigv4_active,
            is_egress_injection_active,
            is_service_tunnels_enabled: is_local
                && (network.is_service_tunnels_enabled || is_manager_service_tunnels_enabled),
        },
    )
    .map_err(orch_driver::DriverError::from)?;

    Ok((
        Arc::new(wrapped),
        PreparedNetwork {
            prompts: Arc::new(handle),
            events: events_rx,
            service_gateway,
            proxy_port,
            extra_internal_ports,
            egress_policy,
            egress_secrets,
        },
    ))
}

struct OrchResolverAdapter(Arc<dyn Resolver>);

#[async_trait]
impl EgressResolver for OrchResolverAdapter {
    async fn resolve_host(&self, host: &str) -> Result<Vec<std::net::IpAddr>, EgressError> {
        self.0
            .resolve(host)
            .await
            .map_err(|err| EgressError::Upstream(err.to_string()))
    }
}

async fn build_service_gateway(
    network: &SessionNetwork,
) -> Result<Option<Arc<ServiceGateway>>, CoreError> {
    let orch_grants: Vec<_> = network
        .config
        .grants
        .iter()
        .filter(|g| g.route == TunnelRoute::Orchestrator)
        .cloned()
        .collect();
    if orch_grants.is_empty() {
        return Ok(None);
    }
    let controller = ActorId::new();
    let mut gateway = ServiceGateway::new(
        controller,
        PolicyEvaluator::new(network.config.policy.clone())?,
        Arc::clone(&network.resolver),
    )?;
    for pem in &network.upstream_ca_pems {
        gateway.add_upstream_root(controller, pem)?;
    }
    for grant in orch_grants {
        gateway.install(controller, grant).await?;
    }
    Ok(Some(Arc::new(gateway)))
}

fn resolved_prompt_timeout(network: &SessionNetwork) -> Duration {
    network
        .config
        .prompt_timeout_seconds
        .map_or(network.prompt_timeout, |secs| {
            Duration::from_secs(u64::from(secs))
        })
}

pub(in crate::manager) fn write_readonly_trust_file(
    home: &Path,
    ca: &CertificateAuthority,
) -> Result<PathBuf, CoreError> {
    write_readonly_pem_file(home, &ca.trust_pem())
}

fn write_readonly_pem_file(home: &Path, pem: &str) -> Result<PathBuf, CoreError> {
    let trust_file = home.join("proxy-ca.pem");
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&trust_file)
        .map_err(|error| CoreError::io("create session proxy trust", error))?;
    file.write_all(pem.as_bytes())
        .map_err(|error| CoreError::io("write session proxy trust", error))?;
    file.sync_all()
        .map_err(|error| CoreError::io("sync session proxy trust", error))?;
    let mut permissions = file
        .metadata()
        .map_err(|error| CoreError::io("inspect session proxy trust", error))?
        .permissions();
    permissions.set_readonly(true);
    file.set_permissions(permissions)
        .map_err(|error| CoreError::io("protect session proxy trust", error))?;
    Ok(trust_file)
}

fn random_hex_8() -> Result<String, CoreError> {
    let mut buf = [0_u8; 8];
    getrandom::fill(&mut buf).map_err(|_| CoreError::Conflict("CSPRNG unavailable"))?;
    Ok(hex::encode(buf))
}

fn random_hex_16() -> Result<String, CoreError> {
    let mut buf = [0_u8; 16];
    getrandom::fill(&mut buf).map_err(|_| CoreError::Conflict("CSPRNG unavailable"))?;
    Ok(hex::encode(buf))
}
