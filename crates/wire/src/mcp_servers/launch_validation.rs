use std::collections::BTreeSet;

use crate::mcp_servers::bindings::{
    is_valid_header_prefix, validate_tool_list, validate_transport,
};
use crate::mcp_servers::{
    ExternalMcpLaunchDescriptor, MAX_MCP_CREDENTIAL_BINDINGS, MAX_MCP_TIMEOUT_SECONDS,
    MIN_MCP_TIMEOUT_SECONDS, is_reserved_mcp_env_name, is_valid_mcp_header_name,
    is_valid_mcp_server_id, is_valid_portable_env_name, mcp_header_env_name,
};
use crate::validation::ValidationBuilder;
use crate::{EnsureValid, ValidationErrors};

impl EnsureValid for ExternalMcpLaunchDescriptor {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = ValidationBuilder::default();
        validation.require(
            is_valid_mcp_server_id(&self.id),
            "id",
            "invalid",
            "must be a valid lowercase slug and not reserved",
        );
        validate_transport(&mut validation, &self.transport);
        validation.require(
            self.env_leases.is_empty() || self.transport.is_stdio(),
            "env_leases",
            "unsupported",
            "environment leases are only allowed on stdio transports",
        );
        validation.require(
            self.env_leases.len() <= MAX_MCP_CREDENTIAL_BINDINGS,
            "env_leases",
            "too_many",
            "must contain at most 16 environment leases",
        );
        let mut seen_env = BTreeSet::new();
        for (index, item) in self.env_leases.iter().enumerate() {
            let field = format!("env_leases[{index}]");
            validation.require(
                is_valid_portable_env_name(&item.env_name)
                    && !is_reserved_mcp_env_name(&item.env_name),
                &format!("{field}.env_name"),
                "invalid",
                "must be a non-reserved portable environment identifier",
            );
            validation.require(
                seen_env.insert(item.env_name.as_str()),
                &format!("{field}.env_name"),
                "duplicate",
                "duplicate environment lease",
            );
            validation.merge(item.lease.ensure_valid(), &format!("{field}.lease"));
        }
        validation.require(
            self.header_leases.is_empty() || self.transport.is_network(),
            "header_leases",
            "unsupported",
            "header leases are only allowed on HTTP/SSE transports",
        );
        validation.require(
            self.header_leases.len() <= MAX_MCP_CREDENTIAL_BINDINGS,
            "header_leases",
            "too_many",
            "must contain at most 16 header leases",
        );
        let mut seen_headers = BTreeSet::new();
        let mut seen_header_envs = BTreeSet::new();
        for (index, item) in self.header_leases.iter().enumerate() {
            let field = format!("header_leases[{index}]");
            validation.require(
                is_valid_mcp_header_name(&item.header_name),
                &format!("{field}.header_name"),
                "invalid",
                "must be a valid non-hop-by-hop HTTP header name",
            );
            let env_name = mcp_header_env_name(&item.header_name);
            validation.require(
                seen_headers.insert(item.header_name.to_ascii_lowercase())
                    && seen_header_envs.insert(env_name),
                &format!("{field}.header_name"),
                "duplicate",
                "duplicate or colliding header lease",
            );
            if let Some(prefix) = &item.value_prefix {
                validation.require(
                    is_valid_header_prefix(prefix),
                    &format!("{field}.value_prefix"),
                    "invalid",
                    "must be bounded printable text without control characters",
                );
            }
            validation.merge(item.lease.ensure_valid(), &format!("{field}.lease"));
        }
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
