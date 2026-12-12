use std::path::PathBuf;

use gatehouse_wire::{
    EnsureValid, ExecutionTarget, HarnessKind, HarnessOptions, ProviderSessionId, SessionId,
};
use orch_runtime::{
    BackendKind, EnvironmentValue, LaunchSpec, Mount, SecretString, StagedWorkspaceInput,
};

use crate::DriverError;
use crate::launch_spec::{apply_execution, insert_base_environment};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpBridgeTransport {
    Stdio {
        command: String,
        args: Vec<String>,
    },
    Http {
        url: String,
        bearer_token_env_var: String,
    },
}

/// Controlled MCP server injection configured by the orchestrator when agent tools are enabled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpBridgeInjection {
    pub transport: McpBridgeTransport,
    pub env_vars: Vec<(String, EnvironmentValue)>,
    pub mcp_ca_pem: Option<String>,
    pub http_bearer_secret: Option<SecretString>,
}

/// Governed external MCP server shim configured by the orchestrator (zero secrets in argv).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalMcpInjection {
    pub id: String,
    pub transport: McpBridgeTransport,
    pub env_vars: Vec<(String, EnvironmentValue)>,
    pub timeout_seconds: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriverLaunchContext {
    pub session_id: SessionId,
    pub harness: HarnessKind,
    pub workspace: PathBuf,
    pub home: PathBuf,
    pub execution: ExecutionTarget,
    pub options: HarnessOptions,
    pub resume_provider_session_id: Option<ProviderSessionId>,
    pub mcp_bridge: Option<McpBridgeInjection>,
    pub staged_workspace: Option<StagedWorkspaceInput>,
    pub external_mcp_servers: Vec<ExternalMcpInjection>,
}

impl DriverLaunchContext {
    pub fn ensure_valid(&self) -> Result<(), DriverError> {
        if !self.workspace.is_absolute() {
            return Err(DriverError::context("workspace", "must be absolute"));
        }
        if !self.home.is_absolute() {
            return Err(DriverError::context("home", "must be absolute"));
        }
        self.execution.ensure_valid()?;
        self.options.ensure_valid()?;
        if let Some(provider_session_id) = &self.resume_provider_session_id {
            provider_session_id.ensure_valid()?;
        }
        if let Some(staged) = &self.staged_workspace {
            staged.ensure_valid()?;
        }
        Ok(())
    }

    pub fn launch_spec(
        &self,
        backend: BackendKind,
        executable: impl Into<String>,
    ) -> Result<LaunchSpec, DriverError> {
        self.ensure_valid()?;
        let (working_directory, home_directory) = runtime_paths(backend, self);
        let mut spec = LaunchSpec::new(executable, working_directory, home_directory);
        apply_execution(&mut spec, &self.execution, backend)?;
        spec.required_capabilities
            .clone_from(&self.options.runtime.required);
        spec.network = match &self.options.runtime.network {
            gatehouse_wire::NetworkAccess::Unrestricted => orch_runtime::NetworkPolicy::Outbound,
            gatehouse_wire::NetworkAccess::Disabled => orch_runtime::NetworkPolicy::None,
            gatehouse_wire::NetworkAccess::Loopback => orch_runtime::NetworkPolicy::Loopback,
            gatehouse_wire::NetworkAccess::Policy { .. } => orch_runtime::NetworkPolicy::Policy,
        };
        if backend == BackendKind::Kubernetes && !self.options.additional_directories.is_empty() {
            return Err(DriverError::context(
                "additional_directories",
                "Kubernetes pods do not support host additional directories",
            ));
        }
        if matches!(
            backend,
            BackendKind::Docker | BackendKind::Podman | BackendKind::Libvirt | BackendKind::Bwrap
        ) {
            spec.mounts = vec![
                Mount {
                    source: self.workspace.clone(),
                    target: PathBuf::from("/workspace"),
                    is_read_only: false,
                },
                Mount {
                    source: self.home.clone(),
                    target: PathBuf::from("/home/agent"),
                    is_read_only: false,
                },
            ];
            for directory in &self.options.additional_directories {
                let path = PathBuf::from(directory);
                if !spec.mounts.iter().any(|mount| mount.target == path) {
                    spec.mounts.push(Mount {
                        source: path.clone(),
                        target: path,
                        is_read_only: false,
                    });
                }
            }
        }
        insert_base_environment(&mut spec)?;
        if let Some(endpoint) = &self.options.provider_endpoint {
            crate::provider::apply_provider(
                &mut spec,
                self.harness,
                endpoint,
                self.options.model.as_deref(),
            )?;
        }
        if let Some(bedrock) = &self.options.provider_bedrock {
            crate::provider::apply_bedrock(&mut spec, self.harness, bedrock)?;
        }
        if let Some(bridge) = &self.mcp_bridge {
            for (key, value) in &bridge.env_vars {
                match value {
                    EnvironmentValue::Plain(v) => spec.environment.insert_plain(key, v)?,
                    EnvironmentValue::Secret(v) => {
                        spec.environment.insert_secret(key, v.expose_secret())?;
                    }
                }
            }
            spec.mcp_ca_pem.clone_from(&bridge.mcp_ca_pem);
        }
        spec.staged_workspace.clone_from(&self.staged_workspace);
        for external in &self.external_mcp_servers {
            for (key, value) in &external.env_vars {
                if spec.environment.iter().any(|(existing, _)| existing == key) {
                    return Err(DriverError::context(
                        "external_mcp_servers",
                        "external MCP environment variable collides with an existing variable",
                    ));
                }
                match value {
                    EnvironmentValue::Plain(v) => spec.environment.insert_plain(key, v)?,
                    EnvironmentValue::Secret(v) => {
                        spec.environment.insert_secret(key, v.expose_secret())?;
                    }
                }
            }
        }
        Ok(spec)
    }
}

fn runtime_paths(backend: BackendKind, context: &DriverLaunchContext) -> (PathBuf, PathBuf) {
    match backend {
        BackendKind::Local | BackendKind::Firemage => {
            (context.workspace.clone(), context.home.clone())
        }
        BackendKind::Docker
        | BackendKind::Podman
        | BackendKind::Kubernetes
        | BackendKind::Libvirt
        | BackendKind::Firecracker
        | BackendKind::Bwrap => (PathBuf::from("/workspace"), PathBuf::from("/home/agent")),
    }
}
