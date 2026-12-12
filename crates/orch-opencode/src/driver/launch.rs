use std::path::Path;

use gatehouse_wire::ApprovalPolicy;
use orch_driver::{
    DriverError, DriverLaunchContext, ExternalMcpInjection, McpBridgeInjection, McpBridgeTransport,
};
use orch_runtime::{BackendKind, LaunchSpec, PublishedPort};

use crate::auth::BasicCredentials;
use crate::config::OpenCodeConfig;
use crate::error;

pub(crate) struct LaunchPlan {
    pub(crate) spec: LaunchSpec,
    pub(super) directory: String,
}

pub(crate) fn build(
    backend: BackendKind,
    context: &DriverLaunchContext,
    config: &OpenCodeConfig,
    credentials: &BasicCredentials,
) -> Result<LaunchPlan, DriverError> {
    ensure_additional_directories(&context.options.additional_directories)?;
    let (hostname, port, should_publish) = match backend {
        // Local runtimes bind an ephemeral port directly and report it on stdout.
        BackendKind::Local | BackendKind::Firemage => ("127.0.0.1", 0, false),
        // Pod, VM, and bubblewrap runtimes forward guest loopback privately over portforward/channel/vsock/UDS.
        BackendKind::Kubernetes
        | BackendKind::Libvirt
        | BackendKind::Firecracker
        | BackendKind::Bwrap => ("127.0.0.1", config.container_port, true),
        BackendKind::Docker | BackendKind::Podman => ("0.0.0.0", config.container_port, true),
    };
    let mut spec = context.launch_spec(backend, &config.executable)?;
    let directory = spec
        .working_directory
        .to_str()
        .ok_or_else(|| DriverError::context("workspace", "must be valid UTF-8"))?
        .to_owned();
    spec.arguments = vec![
        "serve".to_owned(),
        "--hostname".to_owned(),
        hostname.to_owned(),
        "--port".to_owned(),
        port.to_string(),
        "--mdns=false".to_owned(),
    ];
    if should_publish {
        spec.published_ports = vec![PublishedPort {
            name: "opencode-http".to_owned(),
            container_port: port,
        }];
    }
    if context.options.provider_endpoint.is_some() {
        // The configured catalog is authoritative for this managed gateway.
        spec.environment
            .insert_plain("OPENCODE_DISABLE_MODELS_FETCH", "true")?;
    }
    apply_permissions(
        &mut spec,
        context.options.approval_policy,
        context.mcp_bridge.as_ref(),
        &context.external_mcp_servers,
    )?;
    credentials.inject(&mut spec.environment)?;
    spec.ensure_valid()?;
    Ok(LaunchPlan { spec, directory })
}

fn ensure_additional_directories(directories: &[String]) -> Result<(), DriverError> {
    if directories
        .iter()
        .all(|directory| Path::new(directory).is_absolute())
    {
        return Ok(());
    }
    Err(DriverError::context(
        "options.additional_directories",
        "entries must be absolute authorized paths",
    ))
}

fn apply_permissions(
    spec: &mut LaunchSpec,
    policy: ApprovalPolicy,
    mcp_bridge: Option<&McpBridgeInjection>,
    external_mcp_servers: &[ExternalMcpInjection],
) -> Result<(), DriverError> {
    let existing = spec
        .environment
        .iter()
        .find_map(|(name, value)| (name == "OPENCODE_CONFIG_CONTENT").then_some(value.expose()));
    let mut config: serde_json::Value = existing.map_or_else(
        || Ok(serde_json::json!({})),
        |value| {
            serde_json::from_str(value)
                .map_err(|_| error::protocol("invalid generated OpenCode configuration"))
        },
    )?;
    let object = config
        .as_object_mut()
        .ok_or_else(|| error::protocol("generated OpenCode configuration must be an object"))?;
    let permission = match policy {
        ApprovalPolicy::Untrusted | ApprovalPolicy::OnRequest | ApprovalPolicy::OnFailure => "ask",
        ApprovalPolicy::Never => "deny",
        ApprovalPolicy::FullAccess => "allow",
        ApprovalPolicy::Auto => {
            return Err(error::protocol(
                "OpenCode does not support Auto permission mode",
            ));
        }
    };
    object.insert(
        "permission".into(),
        serde_json::Value::String(permission.into()),
    );
    let mut mcp = serde_json::Map::new();
    if let Some(bridge) = mcp_bridge {
        let entry = match &bridge.transport {
            McpBridgeTransport::Stdio { command, args } => {
                let mut argv = vec![command.clone()];
                argv.extend(args.iter().cloned());
                serde_json::json!({
                    "type": "local",
                    "command": argv,
                    "enabled": true,
                })
            }
            McpBridgeTransport::Http {
                url,
                bearer_token_env_var,
            } => serde_json::json!({
                "type": "remote",
                "url": url,
                "headers": {
                    "Authorization": format!("Bearer {{env:{bearer_token_env_var}}}")
                },
                "enabled": true,
            }),
        };
        mcp.insert("mochiba".into(), entry);
    }
    for external in external_mcp_servers {
        let timeout_ms = u64::from(external.timeout_seconds) * 1_000;
        let entry = match &external.transport {
            McpBridgeTransport::Stdio { command, args } => {
                let mut argv = vec![command.clone()];
                argv.extend(args.iter().cloned());
                serde_json::json!({
                    "type": "local",
                    "command": argv,
                    "enabled": true,
                    "timeout": timeout_ms,
                })
            }
            McpBridgeTransport::Http { url, .. } => serde_json::json!({
                "type": "remote",
                "url": url,
                "enabled": true,
                "timeout": timeout_ms,
            }),
        };
        mcp.insert(external.id.clone(), entry);
    }
    object.insert("mcp".into(), serde_json::Value::Object(mcp));
    let compact = serde_json::to_string(&config)
        .map_err(|_| error::protocol("could not serialize OpenCode configuration"))?;
    if compact.contains('\n') || compact.contains('\r') {
        return Err(error::protocol(
            "OpenCode configuration must remain single-line JSON",
        ));
    }
    spec.environment
        .insert_plain("OPENCODE_CONFIG_CONTENT", compact)?;
    Ok(())
}
