use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Principal, Profile};
use gatehouse_wire::{GitConnectionRecord, GitConnectionSource};
use mochiba_webui_settings_core::{navigation::Route, shared::Notice};

use super::clone_dialog::CloneDialog;
use super::form::GitConnectionForm;
use super::model::{format_permissions, kind_label};

#[component]
pub fn GitConnections(
    client: Client,
    principal: Principal,
    route: Route,
    onnavigate: EventHandler<Route>,
) -> Element {
    let api_conns = client.clone();
    let mut connections = use_resource(move || {
        let api = api_conns.clone();
        async move { api.git_connections().await }
    });
    let api_profiles = client.clone();
    let profiles = use_resource(move || {
        let api = api_profiles.clone();
        async move { api.catalog_all::<Profile>("profiles").await }
    });
    let api_machines = client.clone();
    let machines = use_resource(move || {
        let api = api_machines.clone();
        async move {
            api.catalog_all::<gatehouse_webui_api::Machine>("machines")
                .await
                .map(|rows| rows.into_iter().map(|r| r.value).collect::<Vec<_>>())
        }
    });
    let mut cloning = use_signal(|| None::<GitConnectionRecord>);
    let mut busy_delete = use_signal(|| None::<String>);
    let mut notice = use_signal(String::new);

    let selected = mochiba_webui_settings_core::record_page::selected_id(&route).map(str::to_owned);
    if selected.as_deref() == Some("new") {
        return rsx! {
            GitConnectionForm {
                key: "{selected:?}",
                client,
                principal,
                existing: None,
                onnavigate,
                ondone: move |()| {
                    connections.restart();
                    onnavigate.call(Route::Page("git-connections".into()));
                },
                oncancel: move |()| onnavigate.call(Route::Page("git-connections".into())),
            }
        };
    }

    if let Some(id) = selected {
        return match &*connections.read_unchecked() {
            None => rsx! { p { role: "status", "Loading Git connection…" } },
            Some(Err(err)) => rsx! {
                Notice { message: err.to_string() }
                button { onclick: move |_| connections.restart(), "Retry" }
            },
            Some(Ok(rows)) => match rows.iter().find(|r| r.id == id) {
                None => rsx! {
                    p { role: "alert", "This Git connection is unavailable." }
                    button { onclick: move |_| onnavigate.call(Route::Page("git-connections".into())), "Back to Git Connections" }
                },
                Some(row) if !row.read_only => rsx! {
                    GitConnectionForm {
                        key: "{row.id}-{row.revision:?}",
                        client,
                        principal,
                        existing: Some(row.clone()),
                        onnavigate,
                        ondone: move |()| {
                            connections.restart();
                            onnavigate.call(Route::Page("git-connections".into()));
                        },
                        oncancel: move |()| onnavigate.call(Route::Page("git-connections".into())),
                    }
                },
                Some(row) => rsx! {
                    div { class: "settings-heading",
                        h2 { "{row.label}" }
                        button { onclick: move |_| onnavigate.call(Route::Page("git-connections".into())), "Back" }
                    }
                    p { class: "muted", "Loaded from static server configuration (read-only)." }
                    dl { class: "account-info",
                        div { dt { "Host kind" } dd { "{kind_label(row.kind)}" } }
                        div { dt { "Repository" } dd { class: "git-mono", "{row.repository}" } }
                        div { dt { "Permissions" } dd { "{format_permissions(&row.permissions)}" } }
                    }
                },
            },
        };
    }

    let profile_name = |profile_id: gatehouse_wire::ProfileId| -> String {
        profiles
            .read()
            .as_ref()
            .and_then(|res| res.as_ref().ok())
            .and_then(|rows| rows.iter().find(|p| p.value.id == profile_id))
            .map_or_else(|| profile_id.to_string(), |p| p.value.name.clone())
    };
    let machine_list = machines
        .read()
        .as_ref()
        .and_then(|res| res.as_ref().ok())
        .cloned()
        .unwrap_or_default();

    rsx! {
        div { class: "settings-heading",
            h2 { "Git Connections" }
            button { class: "primary", onclick: move |_| onnavigate.call(Route::Record { page: "git-connections".into(), id: "new".into() }), "New Git connection" }
        }
        p { class: "muted", "Manage GitHub, GitLab, Forgejo, Bitbucket, Azure DevOps, and HTTPS Git connections backed by Vault credentials." }
        Notice { message: notice() }
        if let Some(target) = cloning() {
            CloneDialog {
                key: "clone-{target.id}",
                client: client.clone(),
                connection: target,
                machines: machine_list.clone(),
                oncloned: move |workspace_id| {
                    cloning.set(None);
                    onnavigate.call(Route::Record { page: "workspaces".into(), id: workspace_id });
                },
                onclose: move |()| cloning.set(None),
            }
        }
        match &*connections.read_unchecked() {
            None => rsx! { p { role: "status", "Loading Git connections…" } },
            Some(Err(err)) => rsx! {
                Notice { message: err.to_string() }
                button { onclick: move |_| connections.restart(), "Retry" }
            },
            Some(Ok(rows)) if rows.is_empty() => rsx! {
                p { class: "settings-empty", "No Git connections configured yet. Add a connection to enable one-click cloning, pushes, and pull requests." }
            },
            Some(Ok(rows)) => rsx! {
                div { class: "git-conn-table-wrap",
                    table { class: "git-conn-table",
                        thead {
                            tr {
                                th { "Label" }
                                th { "Kind" }
                                th { "Repository" }
                                th { "Profile" }
                                th { "Permissions" }
                                th { "Source" }
                                th { "Status" }
                                th { "Actions" }
                            }
                        }
                        tbody {
                            for row in rows {
                                tr { key: "{row.id}",
                                    td { strong { "{row.label}" } }
                                    td { "{kind_label(row.kind)}" }
                                    td { class: "git-mono git-repo-cell", "{row.repository}" }
                                    td { "{profile_name(row.profile)}" }
                                    td { "{format_permissions(&row.permissions)}" }
                                    td {
                                        if row.source == GitConnectionSource::Static {
                                            span { class: "git-tag", "Static (read-only)" }
                                        } else {
                                            span { class: "git-tag", "DB" }
                                        }
                                    }
                                    td { if row.enabled { "Enabled" } else { "Disabled" } }
                                    td { class: "git-row-actions",
                                        if row.enabled && row.actor == principal.actor_id {
                                            button {
                                                r#type: "button",
                                                onclick: {
                                                    let record = row.clone();
                                                    move |_| cloning.set(Some(record.clone()))
                                                },
                                                "Clone"
                                            }
                                        }
                                        if !row.read_only {
                                            button {
                                                r#type: "button",
                                                onclick: {
                                                    let id = row.id.clone();
                                                    move |_| onnavigate.call(Route::EditRecord { page: "git-connections".into(), id: id.clone() })
                                                },
                                                "Edit"
                                            }
                                            button {
                                                r#type: "button",
                                                disabled: busy_delete().as_deref() == Some(row.id.as_str()),
                                                onclick: {
                                                    let id = row.id.clone();
                                                    let rev = row.revision.unwrap_or(0);
                                                    let api = client.clone();
                                                    move |_| {
                                                        if busy_delete().is_some() {
                                                            return;
                                                        }
                                                        busy_delete.set(Some(id.clone()));
                                                        notice.set(String::new());
                                                        let api = api.clone();
                                                        let del_id = id.clone();
                                                        spawn(async move {
                                                            match api.delete_git_connection(&del_id, rev).await {
                                                                Ok(()) => connections.restart(),
                                                                Err(err) => notice.set(err.to_string()),
                                                            }
                                                            busy_delete.set(None);
                                                        });
                                                    }
                                                },
                                                "Delete"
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
