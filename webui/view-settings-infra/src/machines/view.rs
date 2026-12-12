use super::fields::{machine_detail_fields, machine_list_subtitle};
use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Machine, Profile};
use mochiba_webui_settings_core::navigation::Route;

#[component]
pub fn Machines(client: Client, route: Route, onnavigate: EventHandler<Route>) -> Element {
    let api = client.clone();
    let mut rows = use_resource(move || {
        let api = api.clone();
        async move { api.catalog_all::<Machine>("machines").await }
    });
    let api = client.clone();
    let profiles = use_resource(move || {
        let api = api.clone();
        async move { api.catalog_all::<Profile>("profiles").await }
    });
    let mut lease_revision = use_signal(|| 0_u32);
    let mut error = use_signal(String::new);
    let mut busy = use_signal(|| false);
    if mochiba_webui_settings_core::record_page::selected_id(&route) == Some("new") {
        return rsx! {
            button {
                onclick: move |_| onnavigate.call(Route::Page("machines".to_owned())),
                "← Back to orchestrators"
            }
            crate::enrollment::Enrollment { client }
        };
    }
    if let Some(id) = mochiba_webui_settings_core::record_page::selected_id(&route) {
        return match &*rows.read_unchecked() {
            Some(Ok(items)) => match items.iter().find(|row| row.id == id) {
                Some(row) => {
                    let profile = profiles
                        .read_unchecked()
                        .as_ref()
                        .and_then(|v| v.as_ref().ok())
                        .and_then(|v| v.iter().find(|p| p.value.id == row.value.profile_id))
                        .map_or_else(
                            || "Unavailable profile".to_owned(),
                            |v| v.value.name.clone(),
                        );
                    let revoke = row.id.clone();
                    let fields = machine_detail_fields(&row.id, &row.value, profile);
                    rsx! {
                        mochiba_webui_settings_core::record_page::DetailPage {
                            title: "Orchestrator".to_owned(),
                            page: "machines".to_owned(),
                            id: row.id.clone(),
                            can_edit: false,
                            onnavigate,
                            fields,
                            h3 { "Runtime capabilities" }
                            div { class: "capabilities",
                                for capability in &row.value.capabilities {
                                    span { class: "capability",
                                        {mochiba_webui_settings_core::record_page::label(capability)}
                                    }
                                }
                            }
                            if let Some(report) = &row.value.runtime_report {
                                if !report.limitations.is_empty() {
                                    ul { class: "runtime-limitations", aria_label: "Reported runtime limitations",
                                        for note in &report.limitations {
                                            li { "{note}" }
                                        }
                                    }
                                }
                            }
                            if !row.value.is_revoked {
                                details {
                                    summary { "Revoke access" }
                                    p { "Disconnect this orchestrator and prevent it from reconnecting." }
                                    button {
                                        class: "danger",
                                        disabled: busy(),
                                        onclick: move |_| {
                                            let api = client.clone();
                                            let id = revoke.clone();
                                            busy.set(true);
                                            spawn(async move {
                                                match api.revoke_machine(&id).await {
                                                    Ok(_) => rows.restart(),
                                                    Err(failure) => error.set(failure.to_string()),
                                                }
                                                busy.set(false);
                                            });
                                        },
                                        "Confirm revocation"
                                    }
                                }
                            }
                            mochiba_webui_settings_core::shared::Notice { message: error() }
                        }
                    }
                }
                None => rsx! { p { role: "alert", "Orchestrator unavailable." } },
            },
            Some(Err(error)) => rsx! { p { role: "alert", "{error}" } },
            None => rsx! { p { "Loading orchestrator…" } },
        };
    }
    rsx! {
        div { class: "settings-heading",
            h2 { "Orchestrators" }
            button {
                class: "primary",
                onclick: move |_| onnavigate.call(Route::Record {
                    page: "machines".to_owned(),
                    id: "new".to_owned(),
                }),
                "Enroll orchestrator"
            }
        }
        p { "Enrolled and on-demand orchestrators connected to Gatehouse. Each orchestrator reports its session runtime and capabilities." }
        button {
            onclick: move |_| {
                rows.restart();
                lease_revision += 1;
            },
            "Refresh orchestrators"
        }
        crate::WorkerLaunch {
            client: client.clone(),
            profile: None,
            onready: move |()| {
                rows.restart();
                lease_revision += 1;
            },
        }
        crate::worker_leases::WorkerLeases {
            client,
            revision: lease_revision,
            onnavigate,
        }
        match &*rows.read_unchecked() {
            None => rsx! { p { "Loading orchestrators…" } },
            Some(Err(error)) => rsx! { p { role: "alert", "{error}" } },
            Some(Ok(items)) => rsx! {
                if items.is_empty() {
                    p { class: "settings-empty", "No orchestrators enrolled." }
                }
                ul { class: "settings-list",
                    for row in items {
                        mochiba_webui_settings_core::record_page::RecordLink {
                            title: row.id.clone(),
                            subtitle: machine_list_subtitle(&row.value),
                            route: Route::Record {
                                page: "machines".to_owned(),
                                id: row.id.clone(),
                            },
                            onnavigate,
                        }
                    }
                }
            },
        }
    }
}
