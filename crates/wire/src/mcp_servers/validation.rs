use crate::mcp_servers::bindings::{
    validate_env_bindings, validate_header_bindings, validate_tool_list, validate_transport,
};
use crate::mcp_servers::{
    ExternalMcpServer, MAX_MCP_DESCRIPTION_BYTES, MAX_MCP_HEADER_NAME_BYTES, MAX_MCP_ID_BYTES,
    MAX_MCP_NAME_BYTES, MAX_MCP_TIMEOUT_SECONDS, MAX_MCP_TOOL_NAME_BYTES, MIN_MCP_TIMEOUT_SECONDS,
    RESERVED_MCP_SERVER_ID,
};
use crate::validation::ValidationBuilder;
use crate::{EnsureValid, ValidationErrors};

const FORBIDDEN_HEADERS: [&str; 9] = [
    "host",
    "content-length",
    "transfer-encoding",
    "connection",
    "keep-alive",
    "proxy-connection",
    "te",
    "trailer",
    "upgrade",
];

const RESERVED_RUNTIME_ENV_EXACT: [&str; 25] = [
    "HOME",
    "PATH",
    "SHELL",
    "USER",
    "LOGNAME",
    "TERM",
    "PWD",
    "OLDPWD",
    "TMPDIR",
    "LD_PRELOAD",
    "LD_LIBRARY_PATH",
    "LD_AUDIT",
    "IFS",
    "ENV",
    "BASH_ENV",
    "HARNESS_AUTH_FILE",
    "NO_PROXY",
    "ALL_PROXY",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "NODE_EXTRA_CA_CERTS",
    "REQUESTS_CA_BUNDLE",
    "NODE_OPTIONS",
    "PYTHONSTARTUP",
    "PYTHONPATH",
];

const RESERVED_RUNTIME_ENV_PREFIXES: [&str; 7] = [
    "DYLD_",
    "LD_",
    "MOCHIBA_MCP_",
    "MOCHIBA_EXT_MCP_",
    "GATEHOUSE_",
    "HTTP_PROXY",
    "HTTPS_PROXY",
];

const RESERVED_PROVIDER_ENV_PREFIXES: [&str; 8] = [
    "ANTHROPIC_",
    "CLAUDE_",
    "OPENAI_",
    "CODEX_",
    "GEMINI_",
    "GOOGLE_",
    "OPENCODE_",
    "AWS_",
];

/// Returns whether `id` is a valid external MCP server slug (`[a-z0-9][a-z0-9_-]*`, 1..=64, not `"mochiba"` or `"new"`).
pub fn is_valid_mcp_server_id(id: &str) -> bool {
    let mut bytes = id.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    id != RESERVED_MCP_SERVER_ID
        && id != "new"
        && id.len() <= MAX_MCP_ID_BYTES
        && (first.is_ascii_lowercase() || first.is_ascii_digit())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// Returns whether `name` is a portable POSIX environment variable identifier (`[A-Za-z_][A-Za-z0-9_]*`, <= 256).
pub fn is_valid_portable_env_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    name.len() <= 256
        && (first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Returns whether `name` is reserved by runtime loaders, proxy settings, or Mochiba bridges.
pub fn is_reserved_runtime_env_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    RESERVED_RUNTIME_ENV_EXACT.contains(&upper.as_str())
        || RESERVED_RUNTIME_ENV_PREFIXES
            .iter()
            .any(|prefix| upper.starts_with(prefix))
}

/// Returns whether `name` is reserved by runtime loaders, AI providers, or Mochiba MCP bridges.
pub fn is_reserved_mcp_env_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    is_reserved_runtime_env_name(&upper)
        || RESERVED_PROVIDER_ENV_PREFIXES
            .iter()
            .any(|prefix| upper.starts_with(prefix))
}

/// Returns whether `name` is a valid, non-hop-by-hop HTTP header token without CR/LF or control chars.
pub fn is_valid_mcp_header_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_MCP_HEADER_NAME_BYTES
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        && !FORBIDDEN_HEADERS.contains(&name.to_ascii_lowercase().as_str())
}

/// Deterministic portable env identifier `MCP_HEADER_<UPPER_SNAKE>` for Vault `allowed_environment_names`.
pub fn mcp_header_env_name(header_name: &str) -> String {
    let mut out = String::from("MCP_HEADER_");
    for ch in header_name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_uppercase());
        } else {
            out.push('_');
        }
    }
    out
}

/// Returns whether `name` is a valid MCP tool identifier (1..=128 printable non-whitespace ASCII bytes).
pub fn is_valid_mcp_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_MCP_TOOL_NAME_BYTES
        && name
            .bytes()
            .all(|b| b.is_ascii_graphic() && !b.is_ascii_control())
}

impl EnsureValid for ExternalMcpServer {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = ValidationBuilder::default();
        validation.require(
            is_valid_mcp_server_id(&self.id),
            "id",
            "invalid",
            "must be a valid lowercase slug and not reserved",
        );
        validation.text(&self.name, "name", MAX_MCP_NAME_BYTES);
        validation.require(
            !self.name.chars().any(char::is_control),
            "name",
            "invalid",
            "must not contain control characters",
        );
        validation.bounded_text(&self.description, "description", MAX_MCP_DESCRIPTION_BYTES);
        validation.require(
            !self.description.chars().any(char::is_control),
            "description",
            "invalid",
            "must not contain control characters",
        );
        validate_transport(&mut validation, &self.transport);
        validate_env_bindings(&mut validation, &self.transport, &self.env_credentials);
        validate_header_bindings(&mut validation, &self.transport, &self.header_credentials);
        validate_tool_list(&mut validation, &self.allowed_tools, "allowed_tools");
        validate_tool_list(&mut validation, &self.denied_tools, "denied_tools");
        validation.require(
            (MIN_MCP_TIMEOUT_SECONDS..=MAX_MCP_TIMEOUT_SECONDS).contains(&self.timeout_seconds),
            "timeout_seconds",
            "out_of_range",
            "must be between 1 and 300 seconds",
        );
        validation.finish()
    }
}
