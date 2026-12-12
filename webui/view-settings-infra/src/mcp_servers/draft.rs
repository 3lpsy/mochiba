use gatehouse_wire::{
    DEFAULT_MCP_TIMEOUT_SECONDS, EnsureValid, ExternalMcpServer, ExternalMcpTransport,
    McpEnvCredentialBinding, McpHeaderCredentialBinding,
};

use super::validation::{parse_lines, validate_draft_inline};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum TransportKind {
    Stdio,
    StreamableHttp,
    Sse,
}

impl TransportKind {
    pub(super) const ALL: [(Self, &'static str); 3] = [
        (Self::Stdio, "Stdio"),
        (Self::StreamableHttp, "Streamable HTTP"),
        (Self::Sse, "SSE"),
    ];
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub(super) struct EnvRow {
    pub env_name: String,
    pub credential_id: String,
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub(super) struct HeaderRow {
    pub header_name: String,
    pub value_prefix: String,
    pub credential_id: String,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct McpServerDraft {
    pub id: String,
    pub name: String,
    pub description: String,
    pub transport_kind: TransportKind,
    pub command: String,
    pub args_text: String,
    pub url: String,
    pub env_rows: Vec<EnvRow>,
    pub header_rows: Vec<HeaderRow>,
    pub allowed_tools_text: String,
    pub denied_tools_text: String,
    pub timeout_seconds: String,
    pub enabled: bool,
    pub approved: bool,
}

impl McpServerDraft {
    pub(super) fn default_new() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            description: String::new(),
            transport_kind: TransportKind::StreamableHttp,
            command: String::new(),
            args_text: String::new(),
            url: String::new(),
            env_rows: Vec::new(),
            header_rows: Vec::new(),
            allowed_tools_text: String::new(),
            denied_tools_text: String::new(),
            timeout_seconds: DEFAULT_MCP_TIMEOUT_SECONDS.to_string(),
            enabled: true,
            approved: false,
        }
    }

    pub(super) fn from_server(server: &ExternalMcpServer) -> Self {
        let (transport_kind, command, args_text, url) = match &server.transport {
            ExternalMcpTransport::Stdio { command, args } => (
                TransportKind::Stdio,
                command.clone(),
                args.join("\n"),
                String::new(),
            ),
            ExternalMcpTransport::StreamableHttp { url } => (
                TransportKind::StreamableHttp,
                String::new(),
                String::new(),
                url.clone(),
            ),
            ExternalMcpTransport::Sse { url } => (
                TransportKind::Sse,
                String::new(),
                String::new(),
                url.clone(),
            ),
        };
        Self {
            id: server.id.clone(),
            name: server.name.clone(),
            description: server.description.clone(),
            transport_kind,
            command,
            args_text,
            url,
            env_rows: server
                .env_credentials
                .iter()
                .map(|row| EnvRow {
                    env_name: row.env_name.clone(),
                    credential_id: row.credential_id.clone(),
                })
                .collect(),
            header_rows: server
                .header_credentials
                .iter()
                .map(|row| HeaderRow {
                    header_name: row.header_name.clone(),
                    value_prefix: row.value_prefix.clone().unwrap_or_default(),
                    credential_id: row.credential_id.clone(),
                })
                .collect(),
            allowed_tools_text: server.allowed_tools.join("\n"),
            denied_tools_text: server.denied_tools.join("\n"),
            timeout_seconds: server.timeout_seconds.to_string(),
            enabled: server.enabled,
            approved: server.approved,
        }
    }

    pub(super) fn build_transport(&self) -> ExternalMcpTransport {
        match self.transport_kind {
            TransportKind::Stdio => ExternalMcpTransport::Stdio {
                command: self.command.trim().to_owned(),
                args: parse_lines(&self.args_text),
            },
            TransportKind::StreamableHttp => ExternalMcpTransport::StreamableHttp {
                url: self.url.trim().to_owned(),
            },
            TransportKind::Sse => ExternalMcpTransport::Sse {
                url: self.url.trim().to_owned(),
            },
        }
    }

    pub(super) fn build_env_bindings(&self) -> Vec<McpEnvCredentialBinding> {
        if self.transport_kind != TransportKind::Stdio {
            return Vec::new();
        }
        self.env_rows
            .iter()
            .filter(|row| !row.env_name.trim().is_empty() || !row.credential_id.trim().is_empty())
            .map(|row| McpEnvCredentialBinding {
                env_name: row.env_name.trim().to_owned(),
                credential_id: row.credential_id.trim().to_owned(),
            })
            .collect()
    }

    pub(super) fn build_header_bindings(&self) -> Vec<McpHeaderCredentialBinding> {
        if self.transport_kind == TransportKind::Stdio {
            return Vec::new();
        }
        self.header_rows
            .iter()
            .filter(|row| {
                !row.header_name.trim().is_empty() || !row.credential_id.trim().is_empty()
            })
            .map(|row| McpHeaderCredentialBinding {
                header_name: row.header_name.trim().to_owned(),
                credential_id: row.credential_id.trim().to_owned(),
                value_prefix: (!row.value_prefix.is_empty()).then(|| row.value_prefix.clone()),
            })
            .collect()
    }

    /// Returns whether transport, credential bindings, or widened tool filters invalidate prior approval.
    pub(super) fn is_approval_invalidated(&self, existing: &ExternalMcpServer) -> bool {
        if self.build_transport() != existing.transport
            || self.build_env_bindings() != existing.env_credentials
            || self.build_header_bindings() != existing.header_credentials
        {
            return true;
        }
        let next_allowed = parse_lines(&self.allowed_tools_text);
        let next_denied = parse_lines(&self.denied_tools_text);
        if !existing.allowed_tools.is_empty()
            && (next_allowed.is_empty()
                || next_allowed
                    .iter()
                    .any(|tool| !existing.allowed_tools.contains(tool)))
        {
            return true;
        }
        existing
            .denied_tools
            .iter()
            .any(|tool| !next_denied.contains(tool))
    }

    pub(super) fn validate_inline(&self) -> Vec<String> {
        validate_draft_inline(self)
    }

    pub(super) fn to_server(&self) -> Result<ExternalMcpServer, String> {
        let issues = self.validate_inline();
        if let Some(first) = issues.into_iter().next() {
            return Err(first);
        }
        let timeout_seconds = self
            .timeout_seconds
            .trim()
            .parse::<u32>()
            .map_err(|_| "Timeout must be a whole number of seconds.".to_owned())?;
        let server = ExternalMcpServer {
            id: self.id.trim().to_owned(),
            name: self.name.trim().to_owned(),
            description: self.description.trim().to_owned(),
            transport: self.build_transport(),
            env_credentials: self.build_env_bindings(),
            header_credentials: self.build_header_bindings(),
            enabled: self.enabled,
            approved: self.approved,
            allowed_tools: parse_lines(&self.allowed_tools_text),
            denied_tools: parse_lines(&self.denied_tools_text),
            timeout_seconds,
        };
        server
            .ensure_valid()
            .map_err(|err| err.to_string())
            .map(|()| server)
    }
}
