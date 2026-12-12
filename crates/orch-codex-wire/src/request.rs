use serde::Serialize;
use std::path::Path;

use crate::WireError;
use crate::validation::{MAX_ID_BYTES, ensure_optional_text, ensure_text};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ApprovalPolicy {
    #[serde(rename = "untrusted")]
    Untrusted,
    #[serde(rename = "on-request")]
    OnRequest,
    #[serde(rename = "never")]
    Never,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum SandboxMode {
    #[serde(rename = "read-only")]
    ReadOnly,
    #[serde(rename = "workspace-write")]
    WorkspaceWrite,
    #[serde(rename = "danger-full-access")]
    DangerFullAccess,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeParams {
    pub client_info: ClientInfo,
    pub capabilities: InitializeCapabilities,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClientInfo {
    pub name: String,
    pub title: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeCapabilities {
    pub experimental_api: bool,
    pub mcp_server_openai_form_elicitation: bool,
    pub request_attestation: bool,
}

impl InitializeParams {
    pub fn new(version: impl Into<String>) -> Result<Self, WireError> {
        let value = Self {
            client_info: ClientInfo {
                name: "gatehouse".to_owned(),
                title: "Gatehouse".to_owned(),
                version: version.into(),
            },
            capabilities: InitializeCapabilities {
                experimental_api: true,
                mcp_server_openai_form_elicitation: false,
                request_attestation: false,
            },
        };
        ensure_text(&value.client_info.version, "clientInfo.version", 256)?;
        Ok(value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelListParams {
    pub limit: u16,
    pub include_hidden: bool,
}

impl Default for ModelListParams {
    fn default() -> Self {
        Self {
            limit: 1_000,
            include_hidden: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadStartParams {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub approval_policy: ApprovalPolicy,
    pub cwd: String,
    pub sandbox: SandboxMode,
    pub service_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config: Option<ThreadConfig>,
}

impl ThreadStartParams {
    pub fn ensure_valid(&self) -> Result<(), WireError> {
        ensure_optional_text(self.model.as_deref(), "model", 256)?;
        ensure_text(&self.cwd, "cwd", 4_096)?;
        if !Path::new(&self.cwd).is_absolute() {
            return Err(WireError::invalid("cwd", "must be an absolute path"));
        }
        ensure_text(&self.service_name, "serviceName", 256)?;
        ensure_config(self.config.as_ref())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadResumeParams {
    pub thread_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub approval_policy: ApprovalPolicy,
    pub cwd: String,
    pub sandbox: SandboxMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config: Option<ThreadConfig>,
}

impl ThreadResumeParams {
    pub fn ensure_valid(&self) -> Result<(), WireError> {
        ensure_text(&self.thread_id, "threadId", MAX_ID_BYTES)?;
        ensure_optional_text(self.model.as_deref(), "model", 256)?;
        ensure_text(&self.cwd, "cwd", 4_096)?;
        if !Path::new(&self.cwd).is_absolute() {
            return Err(WireError::invalid("cwd", "must be an absolute path"));
        }
        ensure_config(self.config.as_ref())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ThreadConfig {
    pub sandbox_workspace_write: WorkspaceWriteConfig,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkspaceWriteConfig {
    pub writable_roots: Vec<String>,
}

impl ThreadConfig {
    pub fn writable_roots(roots: Vec<String>) -> Option<Self> {
        (!roots.is_empty()).then_some(Self {
            sandbox_workspace_write: WorkspaceWriteConfig {
                writable_roots: roots,
            },
        })
    }
}

fn ensure_config(config: Option<&ThreadConfig>) -> Result<(), WireError> {
    let Some(config) = config else {
        return Ok(());
    };
    let roots = &config.sandbox_workspace_write.writable_roots;
    if roots.is_empty() || roots.len() > 64 {
        return Err(WireError::invalid(
            "config.sandbox_workspace_write.writable_roots",
            "must contain one to 64 paths",
        ));
    }
    for root in roots {
        ensure_text(root, "config.sandbox_workspace_write.writable_roots", 4_096)?;
        if !Path::new(root).is_absolute() {
            return Err(WireError::invalid(
                "config.sandbox_workspace_write.writable_roots",
                "must contain absolute paths",
            ));
        }
    }
    Ok(())
}

pub use crate::turn::{TurnInterruptParams, TurnStartParams, UserInput};
