use dioxus::prelude::*;
use gatehouse_webui_api::CredentialRecord;

use super::draft::{EnvRow, HeaderRow, McpServerDraft};

#[component]
pub(super) fn EnvCredentialRows(
    mut draft: Signal<McpServerDraft>,
    credentials: Vec<CredentialRecord>,
) -> Element {
    let rows = draft.read().env_rows.clone();
    let server_id = draft.read().id.trim().to_owned();
    rsx! {
        fieldset { class: "full",
            legend { "Environment credential bindings" }
            p { class: "field-help",
                "Leased Vault secrets scoped to mcp:{server_id} are injected in memory into the stdio process."
            }
            for (index, row) in rows.iter().enumerate() {
                div { class: "mcp-binding-row", key: "env-{index}",
                    label {
                        "Environment variable"
                        input {
                            value: "{row.env_name}",
                            placeholder: "GITHUB_TOKEN",
                            oninput: move |event| {
                                if let Some(entry) = draft.write().env_rows.get_mut(index) {
                                    entry.env_name = event.value();
                                }
                            },
                        }
                    }
                    label {
                        "Vault credential"
                        select {
                            aria_label: "Vault credential for env row {index}",
                            value: "{row.credential_id}",
                            onchange: move |event| {
                                if let Some(entry) = draft.write().env_rows.get_mut(index) {
                                    entry.credential_id = event.value();
                                }
                            },
                            option { value: "", "Select MCP credential" }
                            for cred in &credentials {
                                option {
                                    value: "{cred.metadata.id}",
                                    selected: cred.metadata.id == row.credential_id,
                                    "{cred.metadata.label} ({cred.metadata.id})"
                                }
                            }
                            if !row.credential_id.is_empty()
                                && !credentials.iter().any(|c| c.metadata.id == row.credential_id)
                            {
                                option {
                                    value: "{row.credential_id}",
                                    selected: true,
                                    "{row.credential_id} (unmatched scope)"
                                }
                            }
                        }
                    }
                    button {
                        r#type: "button",
                        class: "subtle",
                        onclick: move |_| {
                            let mut state = draft.write();
                            if index < state.env_rows.len() {
                                state.env_rows.remove(index);
                            }
                        },
                        "Remove"
                    }
                }
            }
            div { class: "settings-actions",
                button {
                    r#type: "button",
                    onclick: move |_| {
                        draft.write().env_rows.push(EnvRow::default());
                    },
                    "Add environment binding"
                }
            }
        }
    }
}

#[component]
pub(super) fn HeaderCredentialRows(
    mut draft: Signal<McpServerDraft>,
    credentials: Vec<CredentialRecord>,
) -> Element {
    let rows = draft.read().header_rows.clone();
    let server_id = draft.read().id.trim().to_owned();
    rsx! {
        fieldset { class: "full",
            legend { "HTTP header credential bindings" }
            p { class: "field-help",
                "Leased Vault secrets scoped to mcp:{server_id} stay on the host proxy and are never exposed to container env."
            }
            for (index, row) in rows.iter().enumerate() {
                div { class: "mcp-binding-row mcp-header-row", key: "hdr-{index}",
                    label {
                        "Header name"
                        input {
                            value: "{row.header_name}",
                            placeholder: "Authorization",
                            oninput: move |event| {
                                if let Some(entry) = draft.write().header_rows.get_mut(index) {
                                    entry.header_name = event.value();
                                }
                            },
                        }
                    }
                    label {
                        "Value prefix (optional)"
                        input {
                            value: "{row.value_prefix}",
                            placeholder: "Bearer ",
                            oninput: move |event| {
                                if let Some(entry) = draft.write().header_rows.get_mut(index) {
                                    entry.value_prefix = event.value();
                                }
                            },
                        }
                    }
                    label {
                        "Vault credential"
                        select {
                            aria_label: "Vault credential for header row {index}",
                            value: "{row.credential_id}",
                            onchange: move |event| {
                                if let Some(entry) = draft.write().header_rows.get_mut(index) {
                                    entry.credential_id = event.value();
                                }
                            },
                            option { value: "", "Select MCP credential" }
                            for cred in &credentials {
                                option {
                                    value: "{cred.metadata.id}",
                                    selected: cred.metadata.id == row.credential_id,
                                    "{cred.metadata.label} ({cred.metadata.id})"
                                }
                            }
                            if !row.credential_id.is_empty()
                                && !credentials.iter().any(|c| c.metadata.id == row.credential_id)
                            {
                                option {
                                    value: "{row.credential_id}",
                                    selected: true,
                                    "{row.credential_id} (unmatched scope)"
                                }
                            }
                        }
                    }
                    button {
                        r#type: "button",
                        class: "subtle",
                        onclick: move |_| {
                            let mut state = draft.write();
                            if index < state.header_rows.len() {
                                state.header_rows.remove(index);
                            }
                        },
                        "Remove"
                    }
                }
            }
            div { class: "settings-actions",
                button {
                    r#type: "button",
                    onclick: move |_| {
                        draft.write().header_rows.push(HeaderRow::default());
                    },
                    "Add header binding"
                }
            }
        }
    }
}
