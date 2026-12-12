use dioxus::prelude::*;
use gatehouse_webui_api::{
    Client, WorkerLeaseState, WorkerTemplate, runtime_backend_label, worker_provisioner_label,
};
use mochiba_webui_settings_core::navigation::Route;
use std::collections::BTreeSet;
use uuid::Uuid;

#[component]
pub(crate) fn WorkerLeases(
    client: Client,
    revision: Signal<u32>,
    onnavigate: EventHandler<Route>,
) -> Element {
    let mut after = use_signal(|| None::<String>);
    let mut releasing = use_signal(BTreeSet::<Uuid>::new);
    let query = client.clone();
    let mut leases = use_resource(move || {
        let api = query.clone();
        let cursor = after();
        let _ = revision();
        async move { api.active_workers(cursor.as_deref()).await }
    });
    let template_query = client.clone();
    let templates = use_resource(move || {
        let api = template_query.clone();
        let _ = revision();
        async move { api.worker_templates().await }
    });
    let mut error = use_signal(String::new);
    let result = leases.read_unchecked();
    let Some(Ok(page)) = result.as_ref() else {
        return rsx! {};
    };
    let template_list = templates
        .read_unchecked()
        .as_ref()
        .and_then(|res| res.as_ref().ok())
        .cloned()
        .unwrap_or_default();
    let next = page.next.clone();
    rsx! {
        if !page.items.is_empty() {
            section { class: "worker-leases",
                h3 { class: "worker-leases-heading", "Active on-demand orchestrators" }
                ul { class: "settings-list", aria_label: "Active on-demand orchestrators",
                    for row in &page.items {
                        li { key: "{row.id}", class: "worker-lease",
                            span {
                                strong { "{row.template_id}" }
                                small { {lease_subtitle(row, &template_list)} }
                            }
                            div { class: "worker-lease-actions",
                                if row.state == WorkerLeaseState::Ready && !row.machine_id.is_empty() {
                                    a {
                                        class: "settings-link",
                                        href: "/settings/machines/{row.machine_id}",
                                        onclick: {
                                            let machine_id = row.machine_id.clone();
                                            move |event| {
                                                event.prevent_default();
                                                onnavigate.call(Route::Record {
                                                    page: "machines".to_owned(),
                                                    id: machine_id.clone(),
                                                });
                                            }
                                        },
                                        "{row.machine_id}"
                                    }
                                }
                                if !matches!(
                                    row.state,
                                    WorkerLeaseState::Releasing | WorkerLeaseState::Released
                                ) {
                                    button {
                                        disabled: releasing.read().contains(&row.id),
                                        onclick: {
                                            let api = client.clone();
                                            let id = row.id;
                                            move |_| {
                                                if !releasing.write().insert(id) {
                                                    return;
                                                }
                                                let api = api.clone();
                                                spawn(async move {
                                                    match api.release_worker(id).await {
                                                        Ok(_) => leases.restart(),
                                                        Err(e) => error.set(e.to_string()),
                                                    }
                                                    releasing.write().remove(&id);
                                                });
                                            }
                                        },
                                        "Release"
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if after().is_some() {
            button { onclick: move |_| after.set(None), "First page" }
        }
        if let Some(next) = next {
            button { onclick: move |_| after.set(Some(next.clone())), "Next page" }
        }
        if !error().is_empty() {
            p { role: "alert", "{error}" }
        }
    }
}

fn lease_subtitle(row: &gatehouse_webui_api::WorkerLease, templates: &[WorkerTemplate]) -> String {
    format_lease_subtitle(row, templates, js_sys::Date::now() / 1000.0)
}

pub(crate) fn format_lease_subtitle(
    row: &gatehouse_webui_api::WorkerLease,
    templates: &[WorkerTemplate],
    now_secs: f64,
) -> String {
    let state = label(row.state);
    let mins = remaining_at(row.expires_at, now_secs);
    let layer = templates
        .iter()
        .find(|template| template.id == row.template_id)
        .map(|template| {
            let provisioner = worker_provisioner_label(template);
            match template.runtime_backend {
                Some(runtime) => {
                    format!("{provisioner} · {} runtime", runtime_backend_label(runtime))
                }
                None => provisioner.into_owned(),
            }
        });
    match layer {
        Some(layer) => format!("{layer} · {state} · {mins} min remaining"),
        None => format!("{state} · {mins} min remaining"),
    }
}

fn remaining_at(seconds: u64, now_secs: f64) -> String {
    let expires = f64::from(u32::try_from(seconds).unwrap_or(u32::MAX));
    format!("{:.0}", ((expires - now_secs) / 60.0).max(0.0).ceil())
}

fn label(state: WorkerLeaseState) -> &'static str {
    match state {
        WorkerLeaseState::Provisioning => "Provisioning",
        WorkerLeaseState::Enrolling => "Enrolling",
        WorkerLeaseState::Ready => "Ready",
        WorkerLeaseState::Releasing => "Releasing",
        WorkerLeaseState::Released => "Released",
    }
}
