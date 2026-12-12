use std::path::Path;

use gatehouse_wire::{ApprovalPolicy, HarnessKind};
use orch_driver::{DriverError, DriverLaunchContext, McpBridgeTransport};
use orch_runtime::{BackendKind, LaunchSpec};

use crate::ClaudeDriverConfig;

pub(crate) fn build_launch_spec(
    context: &DriverLaunchContext,
    backend: BackendKind,
    config: &ClaudeDriverConfig,
) -> Result<LaunchSpec, DriverError> {
    context.ensure_valid()?;
    if context.harness != HarnessKind::Claude {
        return Err(DriverError::context(
            "harness",
            "must select the Claude harness",
        ));
    }
    ensure_additional_directories(&context.options.additional_directories)?;
    let mut spec = context.launch_spec(backend, config.executable.clone())?;
    spec.arguments = base_arguments(context)?;
    spec.ensure_valid()?;
    Ok(spec)
}

fn base_arguments(context: &DriverLaunchContext) -> Result<Vec<String>, DriverError> {
    let mcp_config = mcp_config_json(context)?;
    let mut arguments = strings([
        "--print",
        "--input-format=stream-json",
        "--output-format=stream-json",
        "--verbose",
        "--include-partial-messages",
        "--permission-prompt-tool=stdio",
        "--setting-sources=",
        "--strict-mcp-config",
    ]);
    arguments.push(format!("--mcp-config={mcp_config}"));
    if context.options.approval_policy == ApprovalPolicy::FullAccess
        || context
            .options
            .allowed_approval_policies
            .contains(&ApprovalPolicy::FullAccess)
    {
        arguments.push("--allow-dangerously-skip-permissions".into());
    }
    arguments.push(format!(
        "--permission-mode={}",
        if context.options.is_plan_requested {
            plan_permission_mode(context.options.approval_policy)?
        } else {
            permission_mode(context.options.approval_policy)
        }
    ));
    if let Some(model) = &context.options.model {
        ensure_argument(model, "options.model", 256)?;
        arguments.push(format!("--model={model}"));
    }
    if let Some(max_turns) = context.options.max_turns {
        arguments.push(format!("--max-turns={max_turns}"));
    }
    for directory in &context.options.additional_directories {
        arguments.push(format!("--add-dir={directory}"));
    }
    if let Some(session_id) = &context.resume_provider_session_id {
        orch_claude_wire::ensure_session_id(session_id.as_str())
            .map_err(|error| wire_error(&error))?;
        arguments.push(format!("--resume={session_id}"));
    }
    Ok(arguments)
}

fn ensure_additional_directories(directories: &[String]) -> Result<(), DriverError> {
    for directory in directories {
        ensure_argument(directory, "options.additional_directories", 4_096)?;
        if !Path::new(directory).is_absolute() {
            return Err(DriverError::context(
                "options.additional_directories",
                "entries must be absolute authorized paths",
            ));
        }
    }
    Ok(())
}

fn ensure_argument(value: &str, field: &'static str, limit: usize) -> Result<(), DriverError> {
    if value.trim().is_empty() || value.len() > limit || value.chars().any(char::is_control) {
        return Err(DriverError::context(field, "contains an invalid value"));
    }
    Ok(())
}

pub(crate) fn plan_permission_mode(policy: ApprovalPolicy) -> Result<&'static str, DriverError> {
    if matches!(policy, ApprovalPolicy::Never | ApprovalPolicy::Untrusted) {
        return Err(DriverError::context(
            "plan",
            "Claude plan mode is unavailable with denied permission prompts",
        ));
    }
    Ok("plan")
}

pub(crate) const fn permission_mode(policy: ApprovalPolicy) -> &'static str {
    match policy {
        ApprovalPolicy::Untrusted | ApprovalPolicy::Never => "dontAsk",
        ApprovalPolicy::OnRequest | ApprovalPolicy::OnFailure => "default",
        ApprovalPolicy::Auto => "auto",
        ApprovalPolicy::FullAccess => "bypassPermissions",
    }
}

fn strings<const N: usize>(values: [&str; N]) -> Vec<String> {
    values.into_iter().map(ToOwned::to_owned).collect()
}

fn mcp_config_json(context: &DriverLaunchContext) -> Result<String, DriverError> {
    if context.mcp_bridge.is_none() && context.external_mcp_servers.is_empty() {
        return Ok("{\"mcpServers\":{}}".into());
    }
    let mut servers = serde_json::Map::new();
    if let Some(bridge) = &context.mcp_bridge {
        let server = match &bridge.transport {
            McpBridgeTransport::Stdio { command, args } => serde_json::json!({
                "command": command,
                "args": args,
            }),
            McpBridgeTransport::Http { url, .. } => serde_json::json!({
                "type": "http",
                "url": url,
                "headers": {
                    "Authorization": "Bearer ${MOCHIBA_MCP_TOKEN}"
                }
            }),
        };
        servers.insert("mochiba".into(), server);
    }
    for external in &context.external_mcp_servers {
        let entry = match &external.transport {
            McpBridgeTransport::Stdio { command, args } => serde_json::json!({
                "command": command,
                "args": args,
            }),
            McpBridgeTransport::Http { url, .. } => serde_json::json!({
                "type": "http",
                "url": url,
            }),
        };
        servers.insert(external.id.clone(), entry);
    }
    serde_json::to_string(&serde_json::json!({ "mcpServers": servers }))
        .map_err(|_| DriverError::context("mcp_bridge", "could not serialize MCP config"))
}

fn wire_error(error: &orch_claude_wire::ClaudeWireError) -> DriverError {
    DriverError::context("resume_provider_session_id", error.to_string())
}
