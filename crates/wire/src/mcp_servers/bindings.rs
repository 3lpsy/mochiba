use std::collections::BTreeSet;

use crate::ValidationErrors;
use crate::mcp_servers::validation::{
    is_reserved_mcp_env_name, is_valid_mcp_header_name, is_valid_mcp_tool_name,
    is_valid_portable_env_name, mcp_header_env_name,
};
use crate::mcp_servers::{
    ExternalMcpTransport, MAX_MCP_COMMAND_BYTES, MAX_MCP_CREDENTIAL_BINDINGS,
    MAX_MCP_HEADER_PREFIX_BYTES, MAX_MCP_STDIO_ARG_BYTES, MAX_MCP_STDIO_ARGS,
    MAX_MCP_STDIO_TOTAL_ARG_BYTES, MAX_MCP_TOOL_FILTER_ENTRIES, McpEnvCredentialBinding,
    McpHeaderCredentialBinding, ensure_external_mcp_url_safe,
};
use crate::validation::ValidationBuilder;

/// Validates a stdio MCP executable path and argument vector for direct `execve` without a shell.
pub fn ensure_safe_stdio_command(command: &str, args: &[String]) -> Result<(), ValidationErrors> {
    let mut validation = ValidationBuilder::default();
    let command_ok = !command.is_empty()
        && command.len() <= MAX_MCP_COMMAND_BYTES
        && command.starts_with('/')
        && !command.contains("//")
        && !command
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
        && command
            .split('/')
            .skip(1)
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..");
    validation.require(
        command_ok,
        "command",
        "invalid",
        "must be a clean absolute Unix executable path",
    );
    validation.require(
        args.len() <= MAX_MCP_STDIO_ARGS,
        "args",
        "too_many",
        "must contain at most 64 arguments",
    );
    let mut total = 0_usize;
    for (index, arg) in args.iter().enumerate() {
        validation.require(
            arg.len() <= MAX_MCP_STDIO_ARG_BYTES && !arg.chars().any(char::is_control),
            &format!("args[{index}]"),
            "invalid",
            "argument must be bounded printable text without control characters",
        );
        total = total.saturating_add(arg.len());
    }
    validation.require(
        total <= MAX_MCP_STDIO_TOTAL_ARG_BYTES,
        "args",
        "too_large",
        "total argument length exceeds 8192 bytes",
    );
    validation.finish()
}

pub(super) fn validate_transport(
    validation: &mut ValidationBuilder,
    transport: &ExternalMcpTransport,
) {
    match transport {
        ExternalMcpTransport::Stdio { command, args } => {
            validation.merge(ensure_safe_stdio_command(command, args), "transport");
        }
        ExternalMcpTransport::StreamableHttp { url } | ExternalMcpTransport::Sse { url } => {
            validation.merge(ensure_external_mcp_url_safe(url).map(|_| ()), "transport");
        }
    }
}

pub(super) fn validate_tool_list(
    validation: &mut ValidationBuilder,
    tools: &[String],
    field: &str,
) {
    validation.require(
        tools.len() <= MAX_MCP_TOOL_FILTER_ENTRIES,
        field,
        "too_many",
        "must contain at most 256 tool names",
    );
    let mut seen = BTreeSet::new();
    for (index, tool) in tools.iter().enumerate() {
        let entry_field = format!("{field}[{index}]");
        validation.require(
            is_valid_mcp_tool_name(tool),
            &entry_field,
            "invalid",
            "must be a valid MCP tool name",
        );
        validation.require(
            seen.insert(tool.as_str()),
            &entry_field,
            "duplicate",
            "duplicate tool name",
        );
    }
}

pub(super) fn is_valid_header_prefix(prefix: &str) -> bool {
    prefix.len() <= MAX_MCP_HEADER_PREFIX_BYTES && !prefix.chars().any(char::is_control)
}

fn is_valid_credential_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}

pub(super) fn validate_env_bindings(
    validation: &mut ValidationBuilder,
    transport: &ExternalMcpTransport,
    bindings: &[McpEnvCredentialBinding],
) {
    validation.require(
        bindings.is_empty() || transport.is_stdio(),
        "env_credentials",
        "unsupported",
        "environment credential bindings are only allowed on stdio transports",
    );
    validation.require(
        bindings.len() <= MAX_MCP_CREDENTIAL_BINDINGS,
        "env_credentials",
        "too_many",
        "must contain at most 16 environment credential bindings",
    );
    let mut seen = BTreeSet::new();
    for (index, binding) in bindings.iter().enumerate() {
        let field = format!("env_credentials[{index}]");
        validation.require(
            is_valid_portable_env_name(&binding.env_name)
                && !is_reserved_mcp_env_name(&binding.env_name),
            &format!("{field}.env_name"),
            "invalid",
            "must be a non-reserved portable environment identifier",
        );
        validation.require(
            seen.insert(binding.env_name.as_str()),
            &format!("{field}.env_name"),
            "duplicate",
            "duplicate environment variable binding",
        );
        validation.require(
            is_valid_credential_id(&binding.credential_id),
            &format!("{field}.credential_id"),
            "invalid",
            "must be an ASCII credential identifier",
        );
    }
}

pub(super) fn validate_header_bindings(
    validation: &mut ValidationBuilder,
    transport: &ExternalMcpTransport,
    bindings: &[McpHeaderCredentialBinding],
) {
    validation.require(
        bindings.is_empty() || transport.is_network(),
        "header_credentials",
        "unsupported",
        "header credential bindings are only allowed on HTTP/SSE transports",
    );
    validation.require(
        bindings.len() <= MAX_MCP_CREDENTIAL_BINDINGS,
        "header_credentials",
        "too_many",
        "must contain at most 16 header credential bindings",
    );
    let mut seen_headers = BTreeSet::new();
    let mut seen_env_names = BTreeSet::new();
    for (index, binding) in bindings.iter().enumerate() {
        let field = format!("header_credentials[{index}]");
        validation.require(
            is_valid_mcp_header_name(&binding.header_name),
            &format!("{field}.header_name"),
            "invalid",
            "must be a valid non-hop-by-hop HTTP header name",
        );
        let env_name = mcp_header_env_name(&binding.header_name);
        validation.require(
            seen_headers.insert(binding.header_name.to_ascii_lowercase())
                && seen_env_names.insert(env_name),
            &format!("{field}.header_name"),
            "duplicate",
            "duplicate or colliding HTTP header binding",
        );
        validation.require(
            is_valid_credential_id(&binding.credential_id),
            &format!("{field}.credential_id"),
            "invalid",
            "must be an ASCII credential identifier",
        );
        if let Some(prefix) = &binding.value_prefix {
            validation.require(
                is_valid_header_prefix(prefix),
                &format!("{field}.value_prefix"),
                "invalid",
                "must be bounded printable text without control characters",
            );
        }
    }
}
