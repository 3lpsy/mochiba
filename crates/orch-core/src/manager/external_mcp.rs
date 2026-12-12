use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use gatehouse_wire::{
    CredentialLease, ExternalMcpLaunchDescriptor, ExternalMcpTransport, NetworkPolicy,
    StartSessionEnvelope,
};
use orch_driver::ExternalMcpInjection;
use orch_mcp::{
    ExternalMcpProxyConfig, ExternalMcpProxyHandle, ExternalMcpUpstream, McpToolFilter,
};
use orch_runtime::{BackendKind, SecretString};
use orch_secrets::{CredentialBroker, SessionCredentialScope};

use crate::CoreError;
use crate::manager::SessionExternalMcp;
use crate::manager::external_mcp_network::{
    build_network_upstream, build_stdio_upstream, start_host_proxy,
};
use crate::manager::external_mcp_policy::ensure_network_access_for_descriptors;
use crate::supervision::unix_timestamp_seconds;

pub(crate) struct PreparedExternalMcp {
    pub injections: Vec<ExternalMcpInjection>,
    pub proxies: Vec<ExternalMcpProxyHandle>,
}

/// Redeems external MCP Vault leases via `spawn_blocking`, enforces `NetworkAccess`, and starts host-isolated proxies.
pub(crate) async fn prepare_external_mcp(
    service: SessionExternalMcp,
    envelope: &StartSessionEnvelope,
    network_policy: Option<&NetworkPolicy>,
    home: &Path,
    backend_kind: BackendKind,
) -> Result<PreparedExternalMcp, CoreError> {
    if service.descriptors.is_empty() {
        return Ok(PreparedExternalMcp {
            injections: Vec::new(),
            proxies: Vec::new(),
        });
    }
    // Fail closed on remote backends without host-isolated proxy channels so Vault secrets never enter harness env.
    if !matches!(
        backend_kind,
        BackendKind::Local
            | BackendKind::Firemage
            | BackendKind::Docker
            | BackendKind::Podman
            | BackendKind::Bwrap
    ) {
        return Err(CoreError::Unauthorized(
            "external MCP servers require a host-isolated proxy backend (local, firemage, docker, podman, or bwrap)",
        ));
    }
    ensure_network_access_for_descriptors(
        &service.descriptors,
        &envelope.request.options.runtime.network,
        network_policy,
    )?;
    let bridge_cmd = resolve_bridge_executable(service.bridge_executable.as_deref());
    let redeemed = redeem_all_leases(&service.descriptors, service.broker, service.scope).await?;
    let session_id = envelope.request.session_id.to_string();
    let mut injections = Vec::with_capacity(service.descriptors.len());
    let mut proxies = Vec::new();
    for (idx, desc) in service.descriptors.into_iter().enumerate() {
        let result = prepare_one(
            idx,
            desc,
            &redeemed,
            network_policy,
            &bridge_cmd,
            &session_id,
            envelope,
            home,
            backend_kind,
        )
        .await;
        match result {
            Ok((injection, proxy)) => {
                injections.push(injection);
                proxies.push(proxy);
            }
            Err(error) => {
                shutdown_proxies(&mut proxies).await;
                return Err(error);
            }
        }
    }
    Ok(PreparedExternalMcp {
        injections,
        proxies,
    })
}

pub(crate) async fn shutdown_proxies(proxies: &mut Vec<ExternalMcpProxyHandle>) {
    for mut proxy in proxies.drain(..) {
        proxy.shutdown().await;
    }
}

fn resolve_bridge_executable(configured: Option<&str>) -> String {
    if let Some(path) = configured
        && !path.trim().is_empty()
    {
        return path.to_owned();
    }
    "gatehouse".to_owned()
}

async fn redeem_all_leases(
    descriptors: &[ExternalMcpLaunchDescriptor],
    broker: Option<Arc<dyn CredentialBroker>>,
    scope: SessionCredentialScope,
) -> Result<BTreeMap<(usize, bool, usize), SecretString>, CoreError> {
    let mut to_redeem: Vec<(usize, bool, usize, CredentialLease)> = Vec::new();
    for (idx, desc) in descriptors.iter().enumerate() {
        for (j, item) in desc.env_leases.iter().enumerate() {
            to_redeem.push((idx, false, j, item.lease.clone()));
        }
        for (j, item) in desc.header_leases.iter().enumerate() {
            to_redeem.push((idx, true, j, item.lease.clone()));
        }
    }
    if to_redeem.is_empty() {
        return Ok(BTreeMap::new());
    }
    let broker = broker.ok_or(CoreError::Unauthorized(
        "credential broker unavailable for external MCP leases",
    ))?;
    let now = unix_timestamp_seconds()?;
    // RemoteCredentialBroker::redeem uses blocking gRPC I/O; isolate it off the async executor.
    tokio::task::spawn_blocking(move || {
        let mut out = BTreeMap::new();
        for (idx, is_header, j, lease) in to_redeem {
            let secret = broker.redeem(&lease, &scope, now)?;
            out.insert((idx, is_header, j), secret);
        }
        Ok::<_, orch_secrets::SecretError>(out)
    })
    .await
    .map_err(|_| CoreError::Conflict("external MCP lease redemption task panicked"))?
    .map_err(CoreError::from)
}

#[allow(clippy::too_many_arguments)]
async fn prepare_one(
    idx: usize,
    desc: ExternalMcpLaunchDescriptor,
    redeemed: &BTreeMap<(usize, bool, usize), SecretString>,
    network_policy: Option<&NetworkPolicy>,
    bridge_cmd: &str,
    session_id: &str,
    envelope: &StartSessionEnvelope,
    home: &Path,
    backend_kind: BackendKind,
) -> Result<(ExternalMcpInjection, ExternalMcpProxyHandle), CoreError> {
    let timeout = Duration::from_secs(u64::from(desc.timeout_seconds));
    let upstream: Arc<dyn ExternalMcpUpstream> = match desc.transport {
        ExternalMcpTransport::Stdio { command, args } => {
            build_stdio_upstream(idx, command, args, &desc.env_leases, redeemed)?
        }
        ExternalMcpTransport::StreamableHttp { url } => build_network_upstream(
            idx,
            "streamable_http",
            &url,
            &desc.header_leases,
            timeout,
            redeemed,
            network_policy,
        )?,
        ExternalMcpTransport::Sse { url } => build_network_upstream(
            idx,
            "sse",
            &url,
            &desc.header_leases,
            timeout,
            redeemed,
            network_policy,
        )?,
    };
    let proxy_config = ExternalMcpProxyConfig {
        session_id: session_id.to_owned(),
        server_id: desc.id.clone(),
        filter: McpToolFilter::from_lists(&desc.allowed_tools, &desc.denied_tools),
        timeout,
    };
    start_host_proxy(
        idx,
        desc.id,
        upstream,
        proxy_config,
        desc.timeout_seconds,
        bridge_cmd,
        envelope,
        home,
        backend_kind,
    )
    .await
}
