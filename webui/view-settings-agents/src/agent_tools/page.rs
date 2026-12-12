use dioxus::prelude::*;
use gatehouse_webui_api::{Client, CrossSessionAccessGrant, Profile};
use gatehouse_wire::SessionId;
use mochiba_webui_settings_core::{navigation::Route, shared::Notice};

use super::labels::{permission_label, scope_label};

fn short_id(id: SessionId) -> String {
    let raw = id.to_string();
    raw.get(..8).unwrap_or(&raw).to_owned()
}

fn format_expiry(expires: Option<u64>) -> String {
    match expires {
        Some(unix) => format!("unix {unix}"),
        None => "Session lifetime".to_owned(),
    }
}

#[component]
pub fn AgentToolsGovernance(
    client: Client,
    is_admin: bool,
    onnavigate: EventHandler<Route>,
) -> Element {
    let mut cursor = use_signal(|| Option::<String>::None);
    let mut action_error = use_signal(String::new);
    let mut revoking = use_signal(|| Option::<(SessionId, SessionId)>::None);

    let grants_api = client.clone();
    let mut grants = use_resource(move || {
        let api = grants_api.clone();
        let after = cursor();
        async move { api.active_agent_tool_grants(after.as_deref()).await }
    });

    let profiles_api = client.clone();
    let mut profiles = use_resource(move || {
        let api = profiles_api.clone();
        async move { api.catalog_all::<Profile>("profiles").await }
    });

    let revoke_client = client.clone();
    let revoke = use_callback(move |(source, target): (SessionId, SessionId)| {
        if revoking().is_some() {
            return;
        }
        action_error.set(String::new());
        revoking.set(Some((source, target)));
        let api = revoke_client.clone();
        spawn(async move {
            match api.revoke_cross_session_access(source, target).await {
                Ok(()) => grants.restart(),
                Err(error) => action_error.set(error.to_string()),
            }
            revoking.set(None);
        });
    });

    rsx! {
        div { class: "settings-heading",
            h2 { "Agent tools" }
            button {
                r#type: "button",
                onclick: move |_| {
                    grants.restart();
                    profiles.restart();
                },
                "Refresh"
            }
        }
        p { class: "muted", "Active cross-session access grants and profiles with the Mochiba MCP tool bridge enabled." }
        Notice { message: action_error() }

        section { class: "agent-tools-governance-section", aria_label: "Active cross-session grants",
            h3 { "Active cross-session grants" }
            match &*grants.read_unchecked() {
                None => rsx! { p { class: "muted", "Loading active grants..." } },
                Some(Err(err)) => rsx! {
                    Notice { message: err.to_string() }
                    button { r#type: "button", onclick: move |_| grants.restart(), "Retry" }
                },
                Some(Ok(page)) => rsx! {
                    if page.items.is_empty() {
                        p { class: "muted", "No active cross-session grants on this page." }
                    } else {
                        table { class: "agent-tools-table",
                            thead {
                                tr {
                                    th { "Source" }
                                    th { "Target" }
                                    th { "Permissions" }
                                    th { "Expires" }
                                    th { "" }
                                }
                            }
                            tbody {
                                for grant in &page.items {
                                    {
                                        let grant: &CrossSessionAccessGrant = grant;
                                        let source = grant.source_session_id;
                                        let target = grant.target_session_id;
                                        let perms = grant
                                            .permissions
                                            .iter()
                                            .map(|p| permission_label(*p))
                                            .collect::<Vec<_>>()
                                            .join(", ");
                                        let busy = revoking() == Some((source, target));
                                        rsx! {
                                            tr { key: "{source}:{target}",
                                                td {
                                                    a { href: "/sessions/{source}", title: "{source}", "{short_id(source)}" }
                                                }
                                                td {
                                                    a { href: "/sessions/{target}", title: "{target}", "{short_id(target)}" }
                                                }
                                                td { "{perms}" }
                                                td { "{format_expiry(grant.expires_at_unix_seconds)}" }
                                                td {
                                                    button {
                                                        r#type: "button",
                                                        disabled: busy,
                                                        onclick: move |_| revoke.call((source, target)),
                                                        if busy { "Revoking..." } else { "Revoke" }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if page.next.is_some() || cursor().is_some() {
                        div { class: "settings-actions",
                            if let Some(next) = page.next.clone() {
                                button {
                                    r#type: "button",
                                    onclick: move |_| cursor.set(Some(next.clone())),
                                    "Next page"
                                }
                            }
                            if cursor().is_some() {
                                button {
                                    r#type: "button",
                                    onclick: move |_| cursor.set(None),
                                    "First page"
                                }
                            }
                        }
                    }
                },
            }
        }

        section { class: "agent-tools-governance-section", aria_label: "Profiles with MCP tools enabled",
            h3 { "Profiles with MCP tools enabled" }
            match &*profiles.read_unchecked() {
                None => rsx! { p { class: "muted", "Loading profiles..." } },
                Some(Err(err)) => rsx! {
                    Notice { message: err.to_string() }
                    button { r#type: "button", onclick: move |_| profiles.restart(), "Retry" }
                },
                Some(Ok(rows)) => {
                    let enabled_profiles: Vec<_> = rows
                        .iter()
                        .filter(|row| row.value.agent_tools.enabled)
                        .collect();
                    rsx! {
                        if enabled_profiles.is_empty() {
                            p { class: "muted", "No profiles have Mochiba MCP agent tools enabled yet." }
                        } else {
                            ul { class: "settings-list",
                                for row in enabled_profiles {
                                    {
                                        let id = row.value.id;
                                        let policy = &row.value.agent_tools;
                                        let subtitle = format!(
                                            "{} tools · {} · depth {} · {} children max · {} JIT templates",
                                            policy.allowed_tools.len(),
                                            scope_label(policy.cross_session_scope),
                                            policy.limits.max_spawn_depth,
                                            policy.limits.max_active_children,
                                            policy.allowed_worker_templates.len(),
                                        );
                                        let target_route = if is_admin {
                                            Route::EditProfile(id)
                                        } else {
                                            Route::ViewProfile(id)
                                        };
                                        rsx! {
                                            mochiba_webui_settings_core::record_page::RecordLink {
                                                key: "{id}",
                                                title: row.value.name.clone(),
                                                subtitle,
                                                route: target_route,
                                                onnavigate,
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
