use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use gatehouse_wire::{
    ExecutionTarget, ExternalMcpEnvLease, ExternalMcpHeaderLease, NetworkPolicy,
    StartSessionEnvelope,
};
use orch_driver::{ExternalMcpInjection, McpBridgeTransport};
use orch_mcp::{
    DnsResolver, ExternalMcpProxyConfig, ExternalMcpProxyHandle, ExternalMcpUpstream, SseUpstream,
    StdioUpstream, StreamableHttpUpstream, SystemDnsResolver, start_external_loopback_proxy,
    start_external_uds_proxy,
};
use orch_runtime::{BackendKind, EnvironmentValue, SecretString};

use crate::CoreError;
use crate::manager::external_mcp_policy::ip_allow_check_for_policy;

pub(super) fn build_stdio_upstream(
    idx: usize,
    command: String,
    args: Vec<String>,
    env_leases: &[ExternalMcpEnvLease],
    redeemed: &BTreeMap<(usize, bool, usize), SecretString>,
) -> Result<Arc<dyn ExternalMcpUpstream>, CoreError> {
    let mut env = BTreeMap::new();
    for (j, item) in env_leases.iter().enumerate() {
        let secret = redeemed
            .get(&(idx, false, j))
            .ok_or(CoreError::Unauthorized("missing redeemed MCP env secret"))?
            .clone();
        env.insert(item.env_name.clone(), secret);
    }
    Ok(Arc::new(
        StdioUpstream::new(command, args, env, None)
            .map_err(|_| CoreError::Unauthorized("unsafe stdio external MCP command"))?,
    ))
}

pub(super) fn build_network_upstream(
    idx: usize,
    transport_kind: &str,
    url: &str,
    header_leases: &[ExternalMcpHeaderLease],
    timeout: Duration,
    redeemed: &BTreeMap<(usize, bool, usize), SecretString>,
    network_policy: Option<&NetworkPolicy>,
) -> Result<Arc<dyn ExternalMcpUpstream>, CoreError> {
    let mut headers = Vec::with_capacity(header_leases.len());
    for (j, item) in header_leases.iter().enumerate() {
        let secret = redeemed
            .get(&(idx, true, j))
            .ok_or(CoreError::Unauthorized(
                "missing redeemed MCP header secret",
            ))?;
        let full = match &item.value_prefix {
            Some(prefix) => SecretString::new(format!("{prefix}{}", secret.expose_secret())),
            None => secret.clone(),
        };
        headers.push((item.header_name.clone(), full));
    }
    let parsed_url = gatehouse_wire::ensure_external_mcp_url_safe(url)
        .map_err(|_| CoreError::Unauthorized("external MCP URL failed SSRF validation"))?;
    let port = parsed_url.port_or_known_default().unwrap_or(443);
    let ip_check = network_policy.map(|policy| ip_allow_check_for_policy(policy, port));
    let resolver: Arc<dyn DnsResolver> = Arc::new(SystemDnsResolver);
    if transport_kind == "streamable_http" {
        Ok(Arc::new(
            StreamableHttpUpstream::new_with_ip_check(url, headers, timeout, resolver, ip_check)
                .map_err(|_| CoreError::Unauthorized("invalid external Streamable HTTP MCP"))?,
        ))
    } else {
        Ok(Arc::new(
            SseUpstream::new_with_ip_check(url, headers, timeout, resolver, ip_check)
                .map_err(|_| CoreError::Unauthorized("invalid external SSE MCP"))?,
        ))
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn start_host_proxy(
    idx: usize,
    server_id: String,
    upstream: Arc<dyn ExternalMcpUpstream>,
    proxy_config: ExternalMcpProxyConfig,
    timeout_seconds: u32,
    bridge_cmd: &str,
    envelope: &StartSessionEnvelope,
    home: &Path,
    backend_kind: BackendKind,
) -> Result<(ExternalMcpInjection, ExternalMcpProxyHandle), CoreError> {
    let token = mint_ephemeral_token()?;
    let token_var = format!("MOCHIBA_EXT_MCP_TOKEN_{idx}");
    match backend_kind {
        BackendKind::Local | BackendKind::Firemage => {
            let handle = start_external_loopback_proxy(upstream, token.clone(), proxy_config)
                .await
                .map_err(|_| CoreError::Conflict("could not start external MCP loopback proxy"))?;
            let addr = handle
                .local_addr()
                .ok_or(CoreError::Conflict("external MCP proxy has no address"))?;
            let upstream_var = format!("MOCHIBA_EXT_MCP_UPSTREAM_{idx}");
            Ok((
                ExternalMcpInjection {
                    id: server_id,
                    transport: McpBridgeTransport::Stdio {
                        command: bridge_cmd.to_owned(),
                        args: vec![
                            "mcp-bridge".into(),
                            "--raw-proxy".into(),
                            "--upstream-env".into(),
                            upstream_var.clone(),
                            "--token-env".into(),
                            token_var.clone(),
                        ],
                    },
                    env_vars: vec![
                        (
                            upstream_var,
                            EnvironmentValue::Plain(format!("http://{addr}/mcp")),
                        ),
                        (token_var, EnvironmentValue::Secret(token)),
                    ],
                    timeout_seconds,
                },
                handle,
            ))
        }
        BackendKind::Docker | BackendKind::Podman | BackendKind::Bwrap => {
            let mcp_dir = home.join(".mcp");
            std::fs::create_dir_all(&mcp_dir)
                .map_err(|e| CoreError::io("create external MCP socket directory", e))?;
            set_mode(&mcp_dir, 0o700)?;
            // Compact socket filename avoids exceeding Linux's 108-byte sockaddr_un sun_path limit.
            let sock_name = format!("ext-{idx}.sock");
            let sock_path = mcp_dir.join(&sock_name);
            let handle =
                start_external_uds_proxy(sock_path.clone(), upstream, token.clone(), proxy_config)
                    .await
                    .map_err(|_| CoreError::Conflict("could not start external MCP UDS proxy"))?;
            if let ExecutionTarget::Docker { uid, gid, .. }
            | ExecutionTarget::Podman { uid, gid, .. } = envelope.request.execution
            {
                chown_best_effort(&mcp_dir, uid, gid);
                chown_best_effort(&sock_path, uid, gid);
            }
            let container_socket = format!("/home/agent/.mcp/{sock_name}");
            Ok((
                ExternalMcpInjection {
                    id: server_id,
                    transport: McpBridgeTransport::Stdio {
                        command: bridge_cmd.to_owned(),
                        args: vec![
                            "mcp-bridge".into(),
                            "--raw-proxy".into(),
                            "--socket".into(),
                            container_socket,
                            "--token-env".into(),
                            token_var.clone(),
                        ],
                    },
                    env_vars: vec![(token_var, EnvironmentValue::Secret(token))],
                    timeout_seconds,
                },
                handle,
            ))
        }
        _ => Err(CoreError::Unauthorized(
            "external MCP servers require a host-isolated proxy backend",
        )),
    }
}

fn mint_ephemeral_token() -> Result<SecretString, CoreError> {
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw)
        .map_err(|_| CoreError::Conflict("could not generate external MCP bridge token"))?;
    Ok(SecretString::new(hex::encode(raw)))
}

fn set_mode(path: &Path, mode: u32) -> Result<(), CoreError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
            .map_err(|e| CoreError::io("chmod external MCP socket dir", e))?;
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
    Ok(())
}

fn chown_best_effort(path: &Path, uid: u32, gid: u32) {
    #[cfg(unix)]
    {
        let _ = nix::unistd::chown(
            path,
            Some(nix::unistd::Uid::from_raw(uid)),
            Some(nix::unistd::Gid::from_raw(gid)),
        );
    }
    #[cfg(not(unix))]
    let _ = (path, uid, gid);
}
