use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use gatehouse_wire::{HarnessCapabilities, HarnessKind};
use orch_driver::{
    DriverError, DriverLaunchContext, HarnessDriver, HarnessSession, McpBridgeTransport,
    ProbeReport, ProbeRequest,
};
use orch_runtime::{ExecutionBackend, RunningProcess};
use tokio::time::timeout;

use crate::bootstrap::bootstrap;
use crate::protocol::Protocol;
use crate::session::CodexSession;
use crate::version::{ensure_supported, harness, parse_version};

const MAX_VERSION_OUTPUT_BYTES: usize = 4_096;

#[derive(Debug, Clone, Default)]
pub struct CodexDriver {
    config: CodexDriverConfig,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexDriverConfig {
    pub executable: String,
    pub termination_grace: Duration,
}

impl Default for CodexDriverConfig {
    fn default() -> Self {
        Self {
            executable: "codex".to_owned(),
            termination_grace: Duration::from_secs(5),
        }
    }
}

impl CodexDriverConfig {
    pub fn ensure_valid(&self) -> Result<(), DriverError> {
        ensure_executable(&self.executable)?;
        if self.termination_grace.is_zero() || self.termination_grace > Duration::from_mins(5) {
            return Err(DriverError::context(
                "termination_grace",
                "must be between 1 nanosecond and 5 minutes",
            ));
        }
        Ok(())
    }
}

impl CodexDriver {
    pub fn new(executable: impl Into<String>) -> Result<Self, DriverError> {
        Self::from_config(CodexDriverConfig {
            executable: executable.into(),
            ..CodexDriverConfig::default()
        })
    }

    pub fn from_config(config: CodexDriverConfig) -> Result<Self, DriverError> {
        config.ensure_valid()?;
        Ok(Self { config })
    }
}

#[async_trait]
impl HarnessDriver for CodexDriver {
    fn kind(&self) -> HarnessKind {
        harness()
    }

    async fn probe(
        &self,
        backend: Arc<dyn ExecutionBackend>,
        request: ProbeRequest,
    ) -> Result<ProbeReport, DriverError> {
        self.config.ensure_valid()?;
        let mut spec = request.launch_spec(backend.kind(), &self.config.executable)?;
        spec.arguments.push("--version".to_owned());
        let process = backend.spawn(spec).await?;
        let process_id = process.id().clone();
        let output = match timeout(request.timeout, version_output(Arc::clone(&process))).await {
            Ok(Ok(output)) => output,
            Ok(Err(error)) => {
                let _ = backend.destroy(&process_id).await;
                return Err(error);
            }
            Err(_) => {
                let _ = backend.destroy(&process_id).await;
                return Err(DriverError::Timeout(harness()));
            }
        };
        let version = parse_version(&output)?;
        ensure_supported(&version)?;
        Ok(ProbeReport {
            harness: harness(),
            executable: self.config.executable.clone(),
            version: Some(version.to_string()),
            capabilities: capabilities(Vec::new()),
            warnings: Vec::new(),
        })
    }

    async fn launch(
        &self,
        backend: Arc<dyn ExecutionBackend>,
        context: DriverLaunchContext,
    ) -> Result<Arc<dyn HarnessSession>, DriverError> {
        self.config.ensure_valid()?;
        context.ensure_valid()?;
        if context.harness != harness() {
            return Err(DriverError::context("harness", "must be codex"));
        }
        let mut spec = context.launch_spec(backend.kind(), &self.config.executable)?;
        spec.arguments = vec![
            "app-server".to_owned(),
            "--listen".to_owned(),
            "stdio://".to_owned(),
        ];
        append_mcp_arguments(&mut spec.arguments, &context)?;
        if let Some(endpoint) = &context.options.provider_endpoint {
            let url = serde_json::to_string(&endpoint.url)
                .map_err(|_| DriverError::context("provider_endpoint", "invalid URL"))?;
            for setting in [
                "model_provider=\"gatehouse\"".to_owned(),
                "model_providers.gatehouse.name=\"Gatehouse\"".to_owned(),
                format!("model_providers.gatehouse.base_url={url}"),
                "model_providers.gatehouse.env_key=\"OPENAI_API_KEY\"".to_owned(),
                "model_providers.gatehouse.wire_api=\"responses\"".to_owned(),
                "model_providers.gatehouse.requires_openai_auth=false".to_owned(),
            ] {
                spec.arguments.extend(["-c".to_owned(), setting]);
            }
        }
        // Codex creates HOME/.codex itself; an explicit, missing CODEX_HOME makes startup fail.
        let runtime_cwd = spec
            .working_directory
            .to_str()
            .ok_or_else(|| DriverError::context("workspace", "must be valid UTF-8"))?
            .to_owned();
        let process = backend.spawn(spec).await?;
        let process_id = process.id().clone();
        let protocol = match Protocol::new(Arc::clone(&process)) {
            Ok(protocol) => Arc::new(protocol),
            Err(error) => {
                let _ = backend.destroy(&process_id).await;
                return Err(error);
            }
        };
        let bootstrap = bootstrap(&protocol, &context, runtime_cwd).await;
        let bootstrap = match bootstrap {
            Ok(bootstrap) => bootstrap,
            Err(error) => {
                protocol.report_startup_failure().await;
                let _ = backend.destroy(&process_id).await;
                return Err(error);
            }
        };
        Ok(Arc::new(CodexSession::new(
            context.session_id,
            protocol,
            bootstrap,
            context.options.max_turns,
            self.config.termination_grace,
        )))
    }
}

fn capabilities(models: Vec<String>) -> HarnessCapabilities {
    HarnessCapabilities {
        planning_method: Some(gatehouse_wire::PlanningMethod::CollaborationMode),
        is_resume_supported: true,
        is_steering_supported: true,
        is_resize_supported: false,
        models,
    }
}

async fn version_output(process: Arc<dyn RunningProcess>) -> Result<String, DriverError> {
    let mut output = Vec::new();
    while let Some(chunk) = process.read_stdout().await? {
        if output.len().saturating_add(chunk.len()) > MAX_VERSION_OUTPUT_BYTES {
            return Err(DriverError::protocol(
                harness(),
                "version output was too large",
            ));
        }
        output.extend_from_slice(&chunk);
    }
    let exit = process.wait().await?;
    if !exit.is_success {
        return Err(DriverError::protocol(
            harness(),
            "version command exited unsuccessfully",
        ));
    }
    String::from_utf8(output)
        .map_err(|_| DriverError::protocol(harness(), "version output was not UTF-8"))
}

fn ensure_executable(executable: &str) -> Result<(), DriverError> {
    if executable.trim().is_empty() || executable.len() > 4_096 || executable.contains('\0') {
        return Err(DriverError::context("executable", "has an invalid value"));
    }
    Ok(())
}

fn append_mcp_arguments(
    arguments: &mut Vec<String>,
    context: &DriverLaunchContext,
) -> Result<(), DriverError> {
    arguments.extend(["-c".to_owned(), "mcp_servers={}".to_owned()]);
    if let Some(bridge) = &context.mcp_bridge {
        match &bridge.transport {
            McpBridgeTransport::Stdio { command, args } => {
                let cmd = serde_json::to_string(command)
                    .map_err(|_| DriverError::context("mcp_bridge", "invalid command"))?;
                let encoded_args = serde_json::to_string(args)
                    .map_err(|_| DriverError::context("mcp_bridge", "invalid args"))?;
                for setting in [
                    format!("mcp_servers.mochiba.command={cmd}"),
                    format!("mcp_servers.mochiba.args={encoded_args}"),
                    "mcp_servers.mochiba.env_vars=[\"MOCHIBA_MCP_TOKEN\",\"MOCHIBA_MCP_TOKEN_EXPIRES_AT\",\"MOCHIBA_MCP_UPSTREAM\",\"MOCHIBA_MCP_SOCKET\",\"MOCHIBA_MCP_ENDPOINT\",\"MOCHIBA_MCP_CA_FILE\",\"MOCHIBA_MCP_CA_PEM_B64\"]".to_owned(),
                ] {
                    arguments.extend(["-c".to_owned(), setting]);
                }
            }
            McpBridgeTransport::Http {
                url,
                bearer_token_env_var,
            } => {
                let encoded_url = serde_json::to_string(url)
                    .map_err(|_| DriverError::context("mcp_bridge", "invalid URL"))?;
                let encoded_env = serde_json::to_string(bearer_token_env_var)
                    .map_err(|_| DriverError::context("mcp_bridge", "invalid env var"))?;
                for setting in [
                    format!("mcp_servers.mochiba.url={encoded_url}"),
                    format!("mcp_servers.mochiba.bearer_token_env_var={encoded_env}"),
                ] {
                    arguments.extend(["-c".to_owned(), setting]);
                }
            }
        }
    }
    for external in &context.external_mcp_servers {
        let id = &external.id;
        match &external.transport {
            McpBridgeTransport::Stdio { command, args } => {
                let cmd = serde_json::to_string(command)
                    .map_err(|_| DriverError::context("external_mcp_servers", "invalid command"))?;
                let encoded_args = serde_json::to_string(args)
                    .map_err(|_| DriverError::context("external_mcp_servers", "invalid args"))?;
                let env_names: Vec<&str> =
                    external.env_vars.iter().map(|(k, _)| k.as_str()).collect();
                let encoded_env = serde_json::to_string(&env_names).map_err(|_| {
                    DriverError::context("external_mcp_servers", "invalid env_vars")
                })?;
                for setting in [
                    format!("mcp_servers.{id}.command={cmd}"),
                    format!("mcp_servers.{id}.args={encoded_args}"),
                    format!("mcp_servers.{id}.env_vars={encoded_env}"),
                    format!(
                        "mcp_servers.{id}.tool_timeout_sec={}",
                        external.timeout_seconds
                    ),
                ] {
                    arguments.extend(["-c".to_owned(), setting]);
                }
            }
            McpBridgeTransport::Http {
                url,
                bearer_token_env_var,
            } => {
                let encoded_url = serde_json::to_string(url)
                    .map_err(|_| DriverError::context("external_mcp_servers", "invalid URL"))?;
                let encoded_env = serde_json::to_string(bearer_token_env_var)
                    .map_err(|_| DriverError::context("external_mcp_servers", "invalid env var"))?;
                for setting in [
                    format!("mcp_servers.{id}.url={encoded_url}"),
                    format!("mcp_servers.{id}.bearer_token_env_var={encoded_env}"),
                    format!(
                        "mcp_servers.{id}.tool_timeout_sec={}",
                        external.timeout_seconds
                    ),
                ] {
                    arguments.extend(["-c".to_owned(), setting]);
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn session_capabilities(models: Vec<String>) -> HarnessCapabilities {
    capabilities(models)
}
