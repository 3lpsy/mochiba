use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Principal};
use gatehouse_wire::{NotificationDestinationRecord, NotificationSettings};

use super::destination_form::DestinationForm;
use super::destinations::DestinationList;

#[component]
pub(crate) fn Notifications(client: Client, principal: Principal) -> Element {
    let api_settings = client.clone();
    let mut settings = use_resource(move || {
        let api = api_settings.clone();
        async move { api.notifications().await }
    });
    let api_dests = client.clone();
    let mut destinations = use_resource(move || {
        let api = api_dests.clone();
        async move { api.notification_destinations().await }
    });
    let mut editing = use_signal(|| None::<Option<NotificationDestinationRecord>>);

    let mut refresh_all = move |()| {
        destinations.restart();
        settings.restart();
    };

    rsx! {
        section { id: "notification-settings", tabindex: -1, class: "notification-settings",
            div { class: "settings-heading",
                h3 { "Notifications" }
                if editing().is_none() {
                    button {
                        r#type: "button",
                        class: "primary",
                        onclick: move |_| editing.set(Some(None)),
                        "Add destination"
                    }
                }
            }
            if let Some(target) = editing() {
                DestinationForm {
                    key: "{target.as_ref().map(|d| d.id.as_str()).unwrap_or(\"new\")}",
                    client: client.clone(),
                    principal: principal.clone(),
                    existing: target,
                    ondone: move |()| {
                        editing.set(None);
                        refresh_all(());
                    },
                    oncancel: move |()| editing.set(None),
                }
            } else {
                match &*destinations.read_unchecked() {
                    Some(Ok(rows)) => rsx! {
                        DestinationList {
                            client: client.clone(),
                            principal: principal.clone(),
                            rows: rows.clone(),
                            onedit: move |row| editing.set(Some(Some(row))),
                            onchange: move |()| refresh_all(()),
                        }
                    },
                    Some(Err(e)) => rsx! {
                        p { role: "alert", "{e}" }
                        button { r#type: "button", onclick: move |_| destinations.restart(), "Retry destinations" }
                    },
                    None => rsx! { p { role: "status", "Loading destinations…" } },
                }
            }
            h4 { "Notification rules" }
            match &*settings.read_unchecked() {
                Some(Ok(value)) if value.destinations.is_empty() && value.rules.is_empty() => rsx! {
                    p { class: "muted", "Enable a destination above to configure event notification rules." }
                },
                Some(Ok(value)) => {
                    let key = format!("{:?}-{}", value.revision, value.destinations.join(","));
                    rsx! {
                        NotificationRules {
                            key: "{key}",
                            client: client.clone(),
                            settings: value.clone(),
                            onchange: move |()| refresh_all(()),
                        }
                    }
                }
                Some(Err(e)) => rsx! {
                    p { role: "alert", "{e}" }
                    button { r#type: "button", onclick: move |_| settings.restart(), "Retry rules" }
                },
                None => rsx! { p { role: "status", "Loading notification rules…" } },
            }
        }
        super::push::PushNotifications { client, actor: principal.actor_id }
    }
}

#[component]
fn NotificationRules(
    client: Client,
    settings: NotificationSettings,
    onchange: EventHandler<()>,
) -> Element {
    let initial = settings
        .destinations
        .first()
        .cloned()
        .or_else(|| settings.rules.first().map(|r| r.destination.clone()))
        .unwrap_or_default();
    let mut dest = use_signal(|| initial);
    let existing = settings
        .rules
        .iter()
        .find(|r| r.destination == dest())
        .cloned();
    rsx! {
        label { "Destination"
            select { value: dest(), onchange: move |e| dest.set(e.value()),
                for name in &settings.destinations {
                    option { value: name.clone(), "{name}" }
                }
                for rule in settings.rules.iter().filter(|r| !settings.destinations.contains(&r.destination)) {
                    option { value: rule.destination.clone(), "{rule.destination} (unavailable)" }
                }
            }
        }
        for selected in [dest()] {
            super::editor::RuleEditor {
                key: "{selected}",
                client: client.clone(),
                settings: settings.clone(),
                destination: selected,
                existing: existing.clone(),
                onchange,
            }
        }
    }
}
