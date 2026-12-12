use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Profile};

use super::validation::format_target;

#[component]
pub fn ProfileMcpServers(client: Client, mut value: Signal<Profile>) -> Element {
    let api = client.clone();
    let mut catalog = use_resource(move || {
        let api = api.clone();
        async move { api.mcp_servers().await }
    });

    rsx! {
        fieldset { class: "full",
            legend { "Allowed external MCP servers" }
            if value.read().allowed_mcp_server_ids.is_empty() {
                p { class: "settings-notice",
                    "No external MCP servers selected. Sessions on this profile stay in strict empty MCP lockdown."
                }
            }
            match &*catalog.read_unchecked() {
                None => rsx! { p { role: "status", "Loading MCP servers…" } },
                Some(Err(failure)) => rsx! {
                    p { role: "alert", "{failure}" }
                    button {
                        r#type: "button",
                        onclick: move |_| catalog.restart(),
                        "Retry MCP servers"
                    }
                },
                Some(Ok(rows)) => {
                    let eligible: Vec<_> = rows
                        .iter()
                        .filter(|row| row.value.enabled && row.value.approved)
                        .collect();
                    let stale: Vec<String> = value
                        .read()
                        .allowed_mcp_server_ids
                        .iter()
                        .filter(|id| !eligible.iter().any(|row| row.value.id == **id))
                        .cloned()
                        .collect();
                    rsx! {
                        div { class: "choice-list",
                            for row in &eligible {
                                {
                                    let id = row.value.id.clone();
                                    let is_checked = value.read().allowed_mcp_server_ids.contains(&id);
                                    let target = format_target(&row.value.transport);
                                    let transport = row.value.transport.kind_name();
                                    rsx! {
                                        label { class: "check choice-row", key: "{row.value.id}",
                                            input {
                                                r#type: "checkbox",
                                                checked: is_checked,
                                                onchange: move |event: FormEvent| {
                                                    if event.checked() {
                                                        value.write().allowed_mcp_server_ids.insert(id.clone());
                                                    } else {
                                                        value.write().allowed_mcp_server_ids.remove(&id);
                                                    }
                                                },
                                            }
                                            span {
                                                "{row.value.name}"
                                                small { "{row.value.id} · {transport} · {target}" }
                                            }
                                        }
                                    }
                                }
                            }
                            for id in stale {
                                label { class: "check choice-row", key: "stale-{id}",
                                    input {
                                        r#type: "checkbox",
                                        checked: true,
                                        onchange: {
                                            let id = id.clone();
                                            move |_| {
                                                value.write().allowed_mcp_server_ids.remove(&id);
                                            }
                                        },
                                    }
                                    span {
                                        "{id}"
                                        small { "Unavailable, disabled, or pending approval. Uncheck to remove." }
                                    }
                                }
                            }
                        }
                        if eligible.is_empty() {
                            p { class: "field-help",
                                "No approved and enabled external MCP servers are available yet."
                            }
                        }
                    }
                }
            }
            mochiba_webui_settings_core::shared::SetupLink {
                page: "mcp-servers",
                label: "Manage external MCP servers",
            }
        }
    }
}
