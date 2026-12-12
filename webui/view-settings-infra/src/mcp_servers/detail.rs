use dioxus::prelude::*;
use gatehouse_webui_api::{ApiError, Client, Versioned};
use gatehouse_wire::{ExternalMcpServer, ExternalMcpTransport};
use mochiba_webui_settings_core::navigation::Route;

#[component]
pub(super) fn McpServerDetail(
    client: Client,
    is_admin: bool,
    record: Versioned<ExternalMcpServer>,
    onnavigate: EventHandler<Route>,
    onchanged: EventHandler<()>,
) -> Element {
    let mut error = use_signal(String::new);
    let mut is_busy = use_signal(|| false);
    let mut is_confirming_delete = use_signal(|| false);

    let server = &record.value;
    let id = server.id.clone();
    let revision = record.revision;
    let is_approved = server.approved;

    let (target_label, target_value, args_value) = match &server.transport {
        ExternalMcpTransport::Stdio { command, args } => (
            "Executable path",
            command.clone(),
            if args.is_empty() {
                "None".to_owned()
            } else {
                args.join(" ")
            },
        ),
        ExternalMcpTransport::StreamableHttp { url } | ExternalMcpTransport::Sse { url } => {
            ("Endpoint URL", url.clone(), String::new())
        }
    };

    let bindings_summary = match &server.transport {
        ExternalMcpTransport::Stdio { .. } => server
            .env_credentials
            .iter()
            .map(|b| format!("{} -> credential {}", b.env_name, b.credential_id))
            .collect::<Vec<_>>()
            .join("\n"),
        ExternalMcpTransport::StreamableHttp { .. } | ExternalMcpTransport::Sse { .. } => server
            .header_credentials
            .iter()
            .map(|b| match b.value_prefix.as_deref() {
                Some(prefix) if !prefix.is_empty() => {
                    format!(
                        "{}: {prefix}<leased> -> credential {}",
                        b.header_name, b.credential_id
                    )
                }
                _ => format!(
                    "{}: <leased> -> credential {}",
                    b.header_name, b.credential_id
                ),
            })
            .collect::<Vec<_>>()
            .join("\n"),
    };

    let mut fields = vec![
        ("Server ID".to_owned(), server.id.clone()),
        ("Description".to_owned(), server.description.clone()),
        (
            "Transport".to_owned(),
            server.transport.kind_name().to_owned(),
        ),
        (target_label.to_owned(), target_value),
    ];
    if server.transport.is_stdio() {
        fields.push(("Arguments".to_owned(), args_value));
    }
    fields.extend([
        (
            "Credential bindings".to_owned(),
            if bindings_summary.is_empty() {
                "None".to_owned()
            } else {
                bindings_summary
            },
        ),
        (
            "Allowed tools".to_owned(),
            if server.allowed_tools.is_empty() {
                "All (unless denied)".to_owned()
            } else {
                server.allowed_tools.join(", ")
            },
        ),
        (
            "Denied tools".to_owned(),
            if server.denied_tools.is_empty() {
                "None".to_owned()
            } else {
                format!("{} (takes precedence)", server.denied_tools.join(", "))
            },
        ),
        ("Timeout".to_owned(), format!("{}s", server.timeout_seconds)),
        (
            "Enabled".to_owned(),
            if server.enabled {
                "Enabled"
            } else {
                "Disabled"
            }
            .to_owned(),
        ),
        (
            "Approval".to_owned(),
            if server.approved {
                "Approved"
            } else {
                "Pending approval"
            }
            .to_owned(),
        ),
        ("Revision".to_owned(), revision.to_string()),
    ]);

    let approve_api = client.clone();
    let approve_id = id.clone();
    let delete_api = client;
    let delete_id = id.clone();
    let edit_id = id;

    rsx! {
        div { class: "record-page",
            div { class: "record-heading",
                button {
                    class: "subtle",
                    onclick: move |_| onnavigate.call(Route::Page("mcp-servers".into())),
                    "← Back to MCP servers"
                }
                if is_admin {
                    div { class: "settings-actions",
                        button {
                            disabled: is_busy(),
                            onclick: move |_| {
                                let api = approve_api.clone();
                                let target_id = approve_id.clone();
                                is_busy.set(true);
                                error.set(String::new());
                                spawn(async move {
                                    let res = api.approve_mcp_server(&target_id, revision, !is_approved).await;
                                    is_busy.set(false);
                                    match res {
                                        Ok(_) => onchanged.call(()),
                                        Err(failure) => error.set(failure.to_string()),
                                    }
                                });
                            },
                            if is_approved { "Revoke approval" } else { "Approve server" }
                        }
                        button {
                            class: "primary",
                            disabled: is_busy(),
                            onclick: move |_| {
                                onnavigate.call(Route::EditRecord {
                                    page: "mcp-servers".into(),
                                    id: edit_id.clone(),
                                });
                            },
                            "Edit"
                        }
                        button {
                            class: "danger",
                            disabled: is_busy(),
                            onclick: move |_| is_confirming_delete.set(true),
                            "Delete"
                        }
                    }
                }
            }
            h2 { "{server.name}" }
            mochiba_webui_settings_core::shared::Notice { message: error() }
            if is_confirming_delete() {
                div { class: "discard-confirm",
                    p { "Delete external MCP server '{server.id}'? Servers still referenced by a profile cannot be deleted." }
                    button {
                        class: "danger",
                        disabled: is_busy(),
                        onclick: move |_| {
                            let api = delete_api.clone();
                            let target_id = delete_id.clone();
                            is_busy.set(true);
                            error.set(String::new());
                            spawn(async move {
                                let res = api.delete_mcp_server(&target_id, revision).await;
                                is_busy.set(false);
                                match res {
                                    Ok(()) => {
                                        is_confirming_delete.set(false);
                                        onchanged.call(());
                                        onnavigate.call(Route::Page("mcp-servers".into()));
                                    }
                                    Err(ApiError::Conflict) => {
                                        is_confirming_delete.set(false);
                                        error.set(
                                            "Cannot delete this server while it is referenced by a profile or was modified concurrently. Remove it from profiles and retry."
                                                .into(),
                                        );
                                    }
                                    Err(failure) => {
                                        is_confirming_delete.set(false);
                                        error.set(failure.to_string());
                                    }
                                }
                            });
                        },
                        "Confirm delete"
                    }
                    button {
                        class: "subtle",
                        onclick: move |_| is_confirming_delete.set(false),
                        "Cancel"
                    }
                }
            }
            dl { class: "record-details",
                for (label, value) in fields {
                    dt { "{label}" }
                    dd { if value.is_empty() { "None" } else { "{value}" } }
                }
            }
            p { class: "settings-notice",
                "Secret values are never stored here. Bound Vault credentials are minted as short-lived leases at session start."
            }
        }
    }
}
