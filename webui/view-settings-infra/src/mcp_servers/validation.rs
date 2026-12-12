use gatehouse_webui_api::CredentialRecord;
use gatehouse_wire::{
    CredentialPurpose, ExternalMcpServer, ExternalMcpTransport, MAX_MCP_TIMEOUT_SECONDS,
    MIN_MCP_TIMEOUT_SECONDS, RESERVED_MCP_SERVER_ID, ensure_external_mcp_url_safe,
    ensure_safe_stdio_command, is_reserved_mcp_env_name, is_valid_mcp_header_name,
    is_valid_mcp_server_id, is_valid_mcp_tool_name, is_valid_portable_env_name,
};

use super::draft::{McpServerDraft, TransportKind};

/// Collects human-readable inline validation issues before submitting to the server.
pub(super) fn validate_draft_inline(draft: &McpServerDraft) -> Vec<String> {
    let mut issues = Vec::new();
    let id = draft.id.trim();
    if id == RESERVED_MCP_SERVER_ID || id == "new" {
        issues.push(format!("Server ID '{id}' is reserved."));
    } else if !is_valid_mcp_server_id(id) {
        issues.push("Server ID must be a lowercase ASCII slug (a-z, 0-9, -, _).".into());
    }
    if draft.name.trim().is_empty() {
        issues.push("Name is required.".into());
    }
    match draft.transport_kind {
        TransportKind::Stdio => {
            let args = parse_lines(&draft.args_text);
            if ensure_safe_stdio_command(draft.command.trim(), &args).is_err() {
                issues.push(
                    "Stdio command must be a clean absolute executable path with printable arguments."
                        .into(),
                );
            }
            for row in draft.build_env_bindings() {
                if !is_valid_portable_env_name(&row.env_name)
                    || is_reserved_mcp_env_name(&row.env_name)
                {
                    issues.push(format!(
                        "Environment variable '{}' is invalid or reserved.",
                        row.env_name
                    ));
                }
                if row.credential_id.is_empty() {
                    issues.push(format!(
                        "Choose a Vault credential for environment variable '{}'.",
                        row.env_name
                    ));
                }
            }
        }
        TransportKind::StreamableHttp | TransportKind::Sse => {
            if ensure_external_mcp_url_safe(draft.url.trim()).is_err() {
                issues.push(
                    "URL must use HTTPS on a public host (localhost, .local, .internal, and private IPs are blocked)."
                        .into(),
                );
            }
            for row in draft.build_header_bindings() {
                if !is_valid_mcp_header_name(&row.header_name) {
                    issues.push(format!(
                        "HTTP header '{}' is invalid or hop-by-hop.",
                        row.header_name
                    ));
                }
                if row.credential_id.is_empty() {
                    issues.push(format!(
                        "Choose a Vault credential for header '{}'.",
                        row.header_name
                    ));
                }
            }
        }
    }
    for tool in parse_lines(&draft.allowed_tools_text)
        .into_iter()
        .chain(parse_lines(&draft.denied_tools_text))
    {
        if !is_valid_mcp_tool_name(&tool) {
            issues.push(format!("Tool name '{tool}' is invalid."));
        }
    }
    match draft.timeout_seconds.trim().parse::<u32>() {
        Ok(secs) if (MIN_MCP_TIMEOUT_SECONDS..=MAX_MCP_TIMEOUT_SECONDS).contains(&secs) => {}
        _ => issues.push(format!(
            "Timeout must be between {MIN_MCP_TIMEOUT_SECONDS} and {MAX_MCP_TIMEOUT_SECONDS} seconds."
        )),
    }
    issues
}

pub(super) fn parse_lines(value: &str) -> Vec<String> {
    value
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

pub(super) fn format_target(transport: &ExternalMcpTransport) -> String {
    match transport {
        ExternalMcpTransport::Stdio { command, .. } => command.clone(),
        ExternalMcpTransport::StreamableHttp { url } | ExternalMcpTransport::Sse { url } => url
            .strip_prefix("https://")
            .and_then(|rest| rest.split('/').next())
            .filter(|host| !host.is_empty())
            .unwrap_or(url.as_str())
            .to_owned(),
    }
}

pub(super) fn credential_count(server: &ExternalMcpServer) -> usize {
    match server.transport {
        ExternalMcpTransport::Stdio { .. } => server.env_credentials.len(),
        ExternalMcpTransport::StreamableHttp { .. } | ExternalMcpTransport::Sse { .. } => {
            server.header_credentials.len()
        }
    }
}

/// Filters active Vault credentials scoped to `CredentialPurpose::McpServer` for `mcp:<server_id>`.
pub(super) fn matching_mcp_credentials<'a>(
    credentials: &'a [CredentialRecord],
    server_id: &str,
) -> Vec<&'a CredentialRecord> {
    let recipient = format!("mcp:{}", server_id.trim());
    credentials
        .iter()
        .filter(|record| {
            record.metadata.is_active
                && record.metadata.ai.is_none()
                && record.metadata.git.is_none()
                && record.metadata.allowed_deliveries.iter().any(|delivery| {
                    delivery.purpose == CredentialPurpose::McpServer
                        && delivery.recipient == recipient
                })
        })
        .collect()
}
