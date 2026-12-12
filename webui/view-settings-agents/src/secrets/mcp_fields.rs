use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{
    is_reserved_mcp_env_name, is_valid_mcp_header_name, is_valid_mcp_server_id,
    is_valid_portable_env_name, mcp_header_env_name,
};

use super::scope::{McpBindingMode, SecretDraft};

/// Validates external MCP server credential delivery and maps HTTP headers to Vault env scope.
pub(super) fn resolve_mcp_delivery(draft: &SecretDraft) -> Result<(String, String), String> {
    let server_id = draft.mcp_server_id.trim();
    if !is_valid_mcp_server_id(server_id) {
        return Err("Enter a valid external MCP server slug (cannot be 'mochiba').".into());
    }
    let env = match draft.mcp_binding_mode {
        McpBindingMode::StdioEnv => {
            let name = draft.environment.trim();
            if !is_valid_portable_env_name(name) || is_reserved_mcp_env_name(name) {
                return Err("Enter a valid non-reserved POSIX environment variable name.".into());
            }
            name.to_owned()
        }
        McpBindingMode::HttpHeader => {
            let header = draft.mcp_header_name.trim();
            if !is_valid_mcp_header_name(header) {
                return Err("Enter a valid non-hop-by-hop HTTP header name.".into());
            }
            mcp_header_env_name(header)
        }
    };
    Ok((env, format!("mcp:{server_id}")))
}

#[component]
pub(super) fn McpSecretFields(client: Client, mut value: Signal<SecretDraft>) -> Element {
    let api = client.clone();
    let catalog = use_resource(move || {
        let api = api.clone();
        async move { api.mcp_servers().await }
    });

    let server_id = value.read().mcp_server_id.clone();
    let mode = value.read().mcp_binding_mode;
    let header_name = value.read().mcp_header_name.clone();
    let header_preview = if header_name.trim().is_empty() {
        String::new()
    } else {
        mcp_header_env_name(header_name.trim())
    };

    rsx! {
        if let Some(Ok(rows)) = &*catalog.read_unchecked() {
            if !rows.is_empty() {
                label { class: "full",
                    "Target external MCP server"
                    select {
                        aria_label: "Target external MCP server",
                        value: "{server_id}",
                        onchange: move |event| {
                            let selected = event.value();
                            if !selected.is_empty() {
                                value.write().mcp_server_id = selected;
                            }
                        },
                        option { value: "", "Choose from catalog or enter slug below" }
                        for row in rows {
                            option {
                                value: "{row.value.id}",
                                selected: row.value.id == server_id,
                                "{row.value.name} ({row.value.id})"
                            }
                        }
                    }
                }
            }
        }
        label { class: "full",
            "MCP server slug"
            input {
                aria_label: "MCP server slug",
                required: true,
                value: "{server_id}",
                placeholder: "linear-mcp",
                oninput: move |event| value.write().mcp_server_id = event.value(),
            }
            small { "Vault delivery recipient is scoped to mcp:{server_id.trim()}." }
        }
        fieldset { class: "full",
            legend { "Credential delivery mode" }
            div { class: "choice-list",
                label { class: "check",
                    input {
                        r#type: "radio",
                        name: "mcp-binding-mode",
                        checked: mode == McpBindingMode::StdioEnv,
                        onchange: move |_| value.write().mcp_binding_mode = McpBindingMode::StdioEnv,
                    }
                    "Stdio environment variable"
                }
                label { class: "check",
                    input {
                        r#type: "radio",
                        name: "mcp-binding-mode",
                        checked: mode == McpBindingMode::HttpHeader,
                        onchange: move |_| value.write().mcp_binding_mode = McpBindingMode::HttpHeader,
                    }
                    "HTTP / SSE header"
                }
            }
        }
        if mode == McpBindingMode::StdioEnv {
            label { class: "full",
                "Target environment variable"
                input {
                    aria_label: "MCP environment variable",
                    required: true,
                    value: "{value.read().environment}",
                    placeholder: "GITHUB_TOKEN",
                    oninput: move |event| value.write().environment = event.value(),
                }
                small { "Portable POSIX variable name injected into the stdio MCP process." }
            }
        } else {
            label { class: "full",
                "HTTP header name"
                input {
                    aria_label: "MCP HTTP header name",
                    required: true,
                    value: "{header_name}",
                    placeholder: "Authorization",
                    oninput: move |event| value.write().mcp_header_name = event.value(),
                }
                if !header_preview.is_empty() {
                    small { "Vault environment scope: {header_preview}" }
                } else {
                    small { "Deterministically mapped to MCP_HEADER_<UPPER_SNAKE> in Vault policy." }
                }
            }
        }
    }
}
