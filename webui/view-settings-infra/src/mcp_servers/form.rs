use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Revision, Versioned};
use gatehouse_wire::{ExternalMcpServer, MAX_MCP_TIMEOUT_SECONDS, MIN_MCP_TIMEOUT_SECONDS};

use super::bindings::{EnvCredentialRows, HeaderCredentialRows};
use super::draft::{McpServerDraft, TransportKind};
use super::validation::matching_mcp_credentials;

#[component]
pub(super) fn McpServerForm(
    client: Client,
    existing: Option<Versioned<ExternalMcpServer>>,
    ondone: EventHandler<String>,
    oncancel: EventHandler<()>,
) -> Element {
    let is_edit = existing.is_some();
    let existing_server = existing.as_ref().map(|row| row.value.clone());
    let expected_revision = existing.as_ref().map(|row| row.revision);
    let mut draft = use_signal(|| {
        existing_server
            .as_ref()
            .map_or_else(McpServerDraft::default_new, McpServerDraft::from_server)
    });
    let mut error = use_signal(String::new);
    let mut is_saving = use_signal(|| false);

    let api = client.clone();
    let credentials_resource = use_resource(move || {
        let api = api.clone();
        async move { api.credentials().await }
    });
    let matching_creds = match &*credentials_resource.read_unchecked() {
        Some(Ok(records)) => matching_mcp_credentials(records, &draft.read().id)
            .into_iter()
            .cloned()
            .collect::<Vec<_>>(),
        _ => Vec::new(),
    };

    let inline_issues = draft.read().validate_inline();
    let approval_invalidated = existing_server
        .as_ref()
        .is_some_and(|orig| orig.approved && draft.read().is_approval_invalidated(orig));
    let kind = draft.read().transport_kind;

    rsx! {
        div { class: "record-page",
            div { class: "record-heading",
                button { class: "subtle", onclick: move |_| oncancel.call(()), "← Cancel" }
            }
            h2 { if is_edit { "Edit MCP server" } else { "Add MCP server" } }
            mochiba_webui_settings_core::shared::Notice { message: error() }
            form {
                onsubmit: move |event: FormEvent| {
                    event.prevent_default();
                    let mut server = match draft.read().to_server() {
                        Ok(server) => server,
                        Err(message) => {
                            error.set(message);
                            return;
                        }
                    };
                    if !is_edit || approval_invalidated {
                        server.approved = false;
                    }
                    let api = client.clone();
                    let id = server.id.clone();
                    let request = Revision {
                        expected_revision,
                        value: server,
                    };
                    is_saving.set(true);
                    error.set(String::new());
                    spawn(async move {
                        let result = api.put_mcp_server(&id, &request).await;
                        is_saving.set(false);
                        match result {
                            Ok(saved) => ondone.call(saved.value.id),
                            Err(failure) => error.set(failure.to_string()),
                        }
                    });
                },
                label {
                    "Server ID"
                    input {
                        value: "{draft.read().id}",
                        disabled: is_edit,
                        placeholder: "linear-mcp",
                        oninput: move |event| draft.write().id = event.value(),
                    }
                    small { "Lowercase ASCII slug (cannot be 'mochiba' or 'new'). Immutable after creation." }
                }
                label {
                    "Name"
                    input {
                        value: "{draft.read().name}",
                        placeholder: "Linear Issues",
                        oninput: move |event| draft.write().name = event.value(),
                    }
                }
                label { class: "full",
                    "Description"
                    input {
                        value: "{draft.read().description}",
                        placeholder: "Read-only issue search and triage tools",
                        oninput: move |event| draft.write().description = event.value(),
                    }
                }
                fieldset { class: "full",
                    legend { "Transport" }
                    div { class: "mcp-transport-group",
                        for (variant, label) in TransportKind::ALL {
                            label { class: "check mcp-transport-option",
                                input {
                                    r#type: "radio",
                                    name: "mcp-transport",
                                    checked: kind == variant,
                                    onchange: move |_| draft.write().transport_kind = variant,
                                }
                                "{label}"
                            }
                        }
                    }
                }
                if kind == TransportKind::Stdio {
                    label { class: "full",
                        "Executable path"
                        input {
                            value: "{draft.read().command}",
                            placeholder: "/usr/local/bin/mcp-server-git",
                            oninput: move |event| draft.write().command = event.value(),
                        }
                        small { "Clean absolute path executed directly without a shell." }
                    }
                    label { class: "full",
                        "Arguments (one per line)"
                        textarea {
                            value: "{draft.read().args_text}",
                            placeholder: "--read-only",
                            oninput: move |event| draft.write().args_text = event.value(),
                        }
                    }
                    EnvCredentialRows { draft, credentials: matching_creds }
                } else {
                    label { class: "full",
                        "Endpoint URL (HTTPS)"
                        input {
                            value: "{draft.read().url}",
                            placeholder: "https://mcp.example.com/v1",
                            oninput: move |event| draft.write().url = event.value(),
                        }
                        small { "HTTPS public host only. Redirects are disabled and resolved IPs are pinned against SSRF." }
                    }
                    HeaderCredentialRows { draft, credentials: matching_creds }
                }
                label {
                    "Allowed tools (one per line, empty allows all)"
                    textarea {
                        value: "{draft.read().allowed_tools_text}",
                        placeholder: "search_issues\nget_issue",
                        oninput: move |event| draft.write().allowed_tools_text = event.value(),
                    }
                }
                label {
                    "Denied tools (one per line)"
                    textarea {
                        value: "{draft.read().denied_tools_text}",
                        placeholder: "delete_issue",
                        oninput: move |event| draft.write().denied_tools_text = event.value(),
                    }
                    small { "Denied tools always take precedence over allowed tools." }
                }
                label {
                    "Tool call timeout (seconds)"
                    input {
                        r#type: "number",
                        min: "{MIN_MCP_TIMEOUT_SECONDS}",
                        max: "{MAX_MCP_TIMEOUT_SECONDS}",
                        value: "{draft.read().timeout_seconds}",
                        oninput: move |event| draft.write().timeout_seconds = event.value(),
                    }
                }
                fieldset { class: "full choice-list",
                    legend { "Status and approval" }
                    label { class: "check",
                        input {
                            r#type: "checkbox",
                            checked: draft.read().enabled,
                            onchange: move |event| draft.write().enabled = event.checked(),
                        }
                        "Enabled"
                    }
                    if approval_invalidated {
                        p { class: "settings-notice",
                            "Transport, credential bindings, or tool filters widened. Saving resets approval to Pending; click 'Approve server' on the detail page to re-approve."
                        }
                    } else if is_edit && draft.read().approved {
                        p { class: "field-help",
                            "Currently approved. Manage approval on the detail page; editing transport, credential bindings, or widening tool access resets approval to Pending."
                        }
                    } else {
                        p { class: "field-help",
                            "Servers require explicit approval via 'Approve server' on the detail page before profile launches can attach them."
                        }
                    }
                }
                if !inline_issues.is_empty() && !draft.read().id.is_empty() {
                    ul { class: "mcp-inline-errors full",
                        for issue in &inline_issues {
                            li { "{issue}" }
                        }
                    }
                }
                div { class: "settings-actions",
                    button {
                        r#type: "submit",
                        class: "primary",
                        disabled: is_saving(),
                        if is_saving() { "Saving…" } else { "Save MCP server" }
                    }
                    button {
                        r#type: "button",
                        class: "subtle",
                        onclick: move |_| oncancel.call(()),
                        "Cancel"
                    }
                }
            }
        }
    }
}
