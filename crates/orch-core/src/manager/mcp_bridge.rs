use std::path::Path;

use base64::Engine as _;
use gatehouse_wire::{ExecutionTarget, NetworkAccess, StartSessionEnvelope};
use orch_driver::{McpBridgeInjection, McpBridgeTransport};
use orch_mcp::SessionBridgeHandle;
use orch_runtime::{BackendKind, EnvironmentValue};

pub(crate) use super::mcp_bridge_helpers::resolve_direct_endpoint_addrs;
use super::mcp_bridge_helpers::{
    chown_best_effort, mint_bridge_token, set_mode, stage_vm_ca_bundle,
};
use crate::CoreError;
use crate::manager::AgentToolsSessionService;

const CONTAINER_MCP_SOCKET: &str = "/home/agent/.mcp/bridge.sock";
const K8S_MCP_CA_PATH: &str = "/var/run/mochiba/mcp-ca.pem";
const VM_MCP_CA_PATH: &str = "/home/agent/.mochiba/mcp-ca.pem";

pub(crate) struct PreparedMcpBridge {
    pub injection: McpBridgeInjection,
    pub handle: Option<SessionBridgeHandle>,
}

/// Starts the per-session MCP bridge AFTER `prepare_home_identity` so UDS sockets never break identity checks.
pub(crate) async fn prepare_mcp_bridge(
    service: AgentToolsSessionService,
    envelope: &StartSessionEnvelope,
    home: &Path,
    backend_kind: BackendKind,
) -> Result<PreparedMcpBridge, CoreError> {
    let command = if service.bridge_executable.trim().is_empty() {
        "gatehouse".to_owned()
    } else {
        service.bridge_executable.clone()
    };
    let transport = McpBridgeTransport::Stdio {
        command,
        args: vec!["mcp-bridge".into()],
    };
    match backend_kind {
        BackendKind::Local | BackendKind::Firemage => {
            prepare_loopback_bridge(service, transport).await
        }
        BackendKind::Docker | BackendKind::Podman | BackendKind::Bwrap => {
            prepare_uds_bridge(service, envelope, home, transport).await
        }
        BackendKind::Kubernetes | BackendKind::Libvirt | BackendKind::Firecracker => {
            prepare_direct_bridge(service, envelope, home, backend_kind, transport)
        }
    }
}

async fn prepare_loopback_bridge(
    service: AgentToolsSessionService,
    transport: McpBridgeTransport,
) -> Result<PreparedMcpBridge, CoreError> {
    let bridge_token = mint_bridge_token()?;
    let handle = orch_mcp::start_loopback_http_bridge(service.upstream, bridge_token.clone())
        .await
        .map_err(|_| CoreError::Conflict("could not start loopback MCP bridge"))?;
    let addr = handle
        .local_addr()
        .ok_or(CoreError::Conflict("loopback MCP bridge has no address"))?;
    let env_vars = vec![
        (
            "MOCHIBA_MCP_TOKEN".into(),
            EnvironmentValue::Secret(bridge_token.clone()),
        ),
        (
            "MOCHIBA_MCP_UPSTREAM".into(),
            EnvironmentValue::Plain(format!("http://{addr}/mcp")),
        ),
    ];
    Ok(PreparedMcpBridge {
        injection: McpBridgeInjection {
            transport,
            env_vars,
            mcp_ca_pem: None,
            http_bearer_secret: Some(bridge_token),
        },
        handle: Some(handle),
    })
}

async fn prepare_uds_bridge(
    service: AgentToolsSessionService,
    envelope: &StartSessionEnvelope,
    home: &Path,
    transport: McpBridgeTransport,
) -> Result<PreparedMcpBridge, CoreError> {
    let bridge_token = mint_bridge_token()?;
    let mcp_dir = home.join(".mcp");
    std::fs::create_dir_all(&mcp_dir)
        .map_err(|e| CoreError::io("create MCP socket directory", e))?;
    set_mode(&mcp_dir, 0o700)?;
    let sock_path = mcp_dir.join("bridge.sock");
    let handle =
        orch_mcp::start_uds_http_bridge(sock_path.clone(), service.upstream, bridge_token.clone())
            .await
            .map_err(|_| CoreError::Conflict("could not start UDS MCP bridge"))?;
    if let ExecutionTarget::Docker { uid, gid, .. } | ExecutionTarget::Podman { uid, gid, .. } =
        envelope.request.execution
    {
        chown_best_effort(&mcp_dir, uid, gid);
        chown_best_effort(&sock_path, uid, gid);
    }
    let env_vars = vec![
        (
            "MOCHIBA_MCP_TOKEN".into(),
            EnvironmentValue::Secret(bridge_token),
        ),
        (
            "MOCHIBA_MCP_SOCKET".into(),
            EnvironmentValue::Plain(CONTAINER_MCP_SOCKET.into()),
        ),
    ];
    Ok(PreparedMcpBridge {
        injection: McpBridgeInjection {
            transport,
            env_vars,
            mcp_ca_pem: None,
            http_bearer_secret: None,
        },
        handle: Some(handle),
    })
}

fn prepare_direct_bridge(
    service: AgentToolsSessionService,
    envelope: &StartSessionEnvelope,
    home: &Path,
    backend_kind: BackendKind,
    transport: McpBridgeTransport,
) -> Result<PreparedMcpBridge, CoreError> {
    // Remote pod/VM runtimes must never weaken NetworkPolicy::None or Loopback; fail closed.
    if !matches!(
        envelope.request.options.runtime.network,
        NetworkAccess::Unrestricted | NetworkAccess::Policy { .. }
    ) {
        return Err(CoreError::Unauthorized(
            "agent tools require outbound or policy network on pod and VM runtimes",
        ));
    }
    let endpoint = service.direct_endpoint.ok_or(CoreError::Unauthorized(
        "agent_tools_endpoint must be configured for pod and VM runtimes",
    ))?;
    let token = service.direct_token.ok_or(CoreError::Unauthorized(
        "agent tools token unavailable for direct runtime delivery",
    ))?;
    let mut env_vars = vec![
        ("MOCHIBA_MCP_TOKEN".into(), EnvironmentValue::Secret(token)),
        (
            "MOCHIBA_MCP_ENDPOINT".into(),
            EnvironmentValue::Plain(endpoint.to_string()),
        ),
    ];
    if let Some(expires_at) = service.direct_expires_at {
        env_vars.push((
            "MOCHIBA_MCP_TOKEN_EXPIRES_AT".into(),
            EnvironmentValue::Plain(expires_at.to_string()),
        ));
    }
    let mut mcp_ca_pem = None;
    if let Some(ca_file) = &service.direct_ca_file {
        let pem = std::fs::read_to_string(ca_file)
            .map_err(|e| CoreError::io("read agent tools CA bundle", e))?;
        match backend_kind {
            BackendKind::Kubernetes => {
                mcp_ca_pem = Some(pem);
                env_vars.push((
                    "MOCHIBA_MCP_CA_FILE".into(),
                    EnvironmentValue::Plain(K8S_MCP_CA_PATH.into()),
                ));
            }
            BackendKind::Firecracker => {
                // Firecracker guests do not bind-mount host home; pass single-line base64 PEM.
                let encoded = base64::engine::general_purpose::STANDARD.encode(pem.as_bytes());
                env_vars.push((
                    "MOCHIBA_MCP_CA_PEM_B64".into(),
                    EnvironmentValue::Plain(encoded),
                ));
            }
            _ => {
                stage_vm_ca_bundle(home, &pem)?;
                env_vars.push((
                    "MOCHIBA_MCP_CA_FILE".into(),
                    EnvironmentValue::Plain(VM_MCP_CA_PATH.into()),
                ));
            }
        }
    }
    Ok(PreparedMcpBridge {
        injection: McpBridgeInjection {
            transport,
            env_vars,
            mcp_ca_pem,
            http_bearer_secret: None,
        },
        handle: None,
    })
}
