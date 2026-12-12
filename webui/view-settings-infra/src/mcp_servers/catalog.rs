use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use mochiba_webui_settings_core::navigation::Route;
use mochiba_webui_settings_core::record_page::{is_editing, selected_id};

use super::detail::McpServerDetail;
use super::form::McpServerForm;
use super::validation::{credential_count, format_target};

#[component]
pub fn McpServers(
    client: Client,
    is_admin: bool,
    route: Route,
    onnavigate: EventHandler<Route>,
) -> Element {
    let api = client.clone();
    let mut catalog = use_resource(move || {
        let api = api.clone();
        async move { api.mcp_servers().await }
    });
    let selected = selected_id(&route).unwrap_or_default();

    if selected == "new" {
        if !is_admin {
            return rsx! { p { role: "alert", "Administrator access is required." } };
        }
        return rsx! {
            McpServerForm {
                client,
                existing: None,
                ondone: move |id| {
                    catalog.restart();
                    onnavigate.call(Route::Record {
                        page: "mcp-servers".into(),
                        id,
                    });
                },
                oncancel: move |()| onnavigate.call(Route::Page("mcp-servers".into())),
            }
        };
    }

    if !selected.is_empty() {
        return match &*catalog.read_unchecked() {
            None => rsx! { p { role: "status", "Loading MCP servers…" } },
            Some(Err(failure)) => rsx! {
                p { role: "alert", "{failure}" }
                button { onclick: move |_| catalog.restart(), "Retry" }
            },
            Some(Ok(rows)) => match rows.iter().find(|row| row.value.id == selected) {
                Some(row) if is_editing(&route) && is_admin => {
                    let cancel_id = selected.to_owned();
                    rsx! {
                        McpServerForm {
                            key: "{selected}-{row.revision}",
                            client,
                            existing: Some(row.clone()),
                            ondone: move |id| {
                                catalog.restart();
                                onnavigate.call(Route::Record {
                                    page: "mcp-servers".into(),
                                    id,
                                });
                            },
                            oncancel: move |()| {
                                onnavigate.call(Route::Record {
                                    page: "mcp-servers".into(),
                                    id: cancel_id.clone(),
                                });
                            },
                        }
                    }
                }
                Some(row) => rsx! {
                    McpServerDetail {
                        key: "{selected}-{row.revision}",
                        client,
                        is_admin,
                        record: row.clone(),
                        onnavigate,
                        onchanged: move |()| catalog.restart(),
                    }
                },
                None => rsx! { p { role: "alert", "MCP server unavailable." } },
            },
        };
    }

    rsx! {
        div { class: "settings-heading",
            h2 { "MCP Servers" }
            if is_admin {
                button {
                    class: "primary",
                    onclick: move |_| {
                        onnavigate.call(Route::Record {
                            page: "mcp-servers".into(),
                            id: "new".into(),
                        });
                    },
                    "Add MCP server"
                }
            }
        }
        p {
            if is_admin {
                "Register and approve external MCP servers, then allowlist them on individual profiles."
            } else {
                "Approved external MCP servers available to your profiles."
            }
        }
        match &*catalog.read_unchecked() {
            None => rsx! { p { role: "status", "Loading MCP servers…" } },
            Some(Err(failure)) => rsx! {
                p { role: "alert", "{failure}" }
                button { onclick: move |_| catalog.restart(), "Retry" }
            },
            Some(Ok(rows)) if rows.is_empty() => rsx! {
                p { class: "settings-empty", "No external MCP servers configured." }
            },
            Some(Ok(rows)) => rsx! {
                table { class: "mcp-catalog-table",
                    thead {
                        tr {
                            th { "Server" }
                            th { "Transport" }
                            th { "Target" }
                            th { "Credentials" }
                            th { "Timeout" }
                            th { "Status" }
                        }
                    }
                    tbody {
                        for row in rows {
                            {
                                let id = row.value.id.clone();
                                let target = format_target(&row.value.transport);
                                let creds = credential_count(&row.value);
                                let transport = row.value.transport.kind_name();
                                rsx! {
                                    tr { key: "{row.value.id}",
                                        td {
                                            button {
                                                class: "mcp-server-link",
                                                onclick: move |_| {
                                                    onnavigate.call(Route::Record {
                                                        page: "mcp-servers".into(),
                                                        id: id.clone(),
                                                    });
                                                },
                                                strong { "{row.value.name}" }
                                                small { class: "mcp-mono", "{row.value.id}" }
                                            }
                                        }
                                        td { span { class: "asset-mode-tag", "{transport}" } }
                                        td { span { class: "mcp-mono", "{target}" } }
                                        td { span { class: "mcp-mono", "{creds}" } }
                                        td { span { class: "mcp-mono", "{row.value.timeout_seconds}s" } }
                                        td {
                                            div { class: "mcp-status-group",
                                                span {
                                                    class: if row.value.enabled {
                                                        "mcp-status-tag"
                                                    } else {
                                                        "mcp-status-tag mcp-status-disabled"
                                                    },
                                                    if row.value.enabled { "Enabled" } else { "Disabled" }
                                                }
                                                span {
                                                    class: if row.value.approved {
                                                        "mcp-status-tag mcp-status-approved"
                                                    } else {
                                                        "mcp-status-tag mcp-status-pending"
                                                    },
                                                    if row.value.approved { "Approved" } else { "Pending approval" }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            },
        }
    }
}
