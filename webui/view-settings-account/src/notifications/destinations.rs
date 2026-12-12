use std::collections::BTreeMap;

use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Principal, Revision};
use gatehouse_wire::{
    NotificationDestinationInput, NotificationDestinationRecord, NotificationDestinationSource,
    NotificationTestResult,
};

use super::model::kind_label;

pub(super) fn is_manageable(row: &NotificationDestinationRecord, principal: &Principal) -> bool {
    if row.read_only {
        return false;
    }
    principal.is_admin
        || (!row.shared
            && row.owner_id == Some(principal.actor_id)
            && row.users.iter().all(|u| *u == principal.actor_id))
}

#[component]
pub(super) fn DestinationList(
    client: Client,
    principal: Principal,
    rows: Vec<NotificationDestinationRecord>,
    onedit: EventHandler<NotificationDestinationRecord>,
    onchange: EventHandler<()>,
) -> Element {
    let mut busy_id = use_signal(|| None::<String>);
    let mut test_results =
        use_signal(BTreeMap::<String, Result<NotificationTestResult, String>>::new);
    let mut error = use_signal(String::new);

    if rows.is_empty() {
        return rsx! {
            p { class: "muted", "No notification destinations configured yet. Add an ntfy topic or HTTPS webhook." }
        };
    }

    rsx! {
        if !error().is_empty() {
            p { role: "alert", "{error}" }
        }
        ul { class: "settings-list",
            for row in rows {
                li { key: "{row.id}", class: "settings-row",
                    div {
                        strong { "{row.label}" }
                        small { class: "muted",
                            " {row.id} · {kind_label(row.kind)} · "
                            if row.enabled { "Enabled" } else { "Disabled" }
                            if row.source == NotificationDestinationSource::Static { " · Static (read-only)" }
                            else if row.read_only { " · Read-only" }
                            if row.shared { " · Shared" }
                        }
                        div { class: "muted", "{row.url}" }
                        if let Some(res) = test_results.read().get(&row.id) {
                            match res {
                                Ok(r) if r.delivered => rsx! {
                                    small { role: "status",
                                        "Test delivered"
                                        if let Some(code) = r.status_code { " (HTTP {code})" }
                                    }
                                },
                                Ok(r) => rsx! {
                                    small { role: "alert",
                                        "Test failed"
                                        if let Some(code) = r.status_code { " (HTTP {code})" }
                                        if let Some(msg) = &r.error { ": {msg}" }
                                    }
                                },
                                Err(msg) => rsx! { small { role: "alert", "{msg}" } },
                            }
                        }
                    }
                    div { class: "settings-actions",
                        button {
                            r#type: "button",
                            disabled: !row.enabled || busy_id().as_deref() == Some(row.id.as_str()),
                            onclick: {
                                let id = row.id.clone();
                                let api = client.clone();
                                move |_| {
                                    if busy_id().is_some() {
                                        return;
                                    }
                                    busy_id.set(Some(id.clone()));
                                    error.set(String::new());
                                    let api = api.clone();
                                    let target = id.clone();
                                    spawn(async move {
                                        let outcome = api
                                            .test_notification_destination(&target)
                                            .await
                                            .map_err(|e| e.to_string());
                                        test_results.write().insert(target, outcome);
                                        busy_id.set(None);
                                    });
                                }
                            },
                            "Test send"
                        }
                        if is_manageable(&row, &principal) {
                            button {
                                r#type: "button",
                                disabled: busy_id().as_deref() == Some(row.id.as_str()),
                                onclick: {
                                    let record = row.clone();
                                    let api = client.clone();
                                    move |_| {
                                        if busy_id().is_some() {
                                            return;
                                        }
                                        busy_id.set(Some(record.id.clone()));
                                        error.set(String::new());
                                        let api = api.clone();
                                        let req = Revision {
                                            expected_revision: record.revision,
                                            value: NotificationDestinationInput {
                                                id: record.id.clone(),
                                                label: record.label.clone(),
                                                kind: record.kind,
                                                url: record.url.clone(),
                                                shared: record.shared,
                                                users: record.users.clone(),
                                                enabled: !record.enabled,
                                                credential_id: record.credential_id.clone(),
                                                auth_mode: record.auth_mode.clone(),
                                                default_headers: record.default_headers.clone(),
                                            },
                                        };
                                        spawn(async move {
                                            match api.put_notification_destination(&req).await {
                                                Ok(_) => onchange.call(()),
                                                Err(e) => error.set(e.to_string()),
                                            }
                                            busy_id.set(None);
                                        });
                                    }
                                },
                                if row.enabled { "Disable" } else { "Enable" }
                            }
                            button {
                                r#type: "button",
                                disabled: busy_id().is_some(),
                                onclick: {
                                    let record = row.clone();
                                    move |_| onedit.call(record.clone())
                                },
                                "Edit"
                            }
                            button {
                                r#type: "button",
                                disabled: busy_id().as_deref() == Some(row.id.as_str()),
                                onclick: {
                                    let id = row.id.clone();
                                    let rev = row.revision.unwrap_or(0);
                                    let api = client.clone();
                                    move |_| {
                                        if busy_id().is_some() {
                                            return;
                                        }
                                        busy_id.set(Some(id.clone()));
                                        error.set(String::new());
                                        let api = api.clone();
                                        let target = id.clone();
                                        spawn(async move {
                                            match api.delete_notification_destination(&target, rev).await {
                                                Ok(()) => onchange.call(()),
                                                Err(e) => error.set(e.to_string()),
                                            }
                                            busy_id.set(None);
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
