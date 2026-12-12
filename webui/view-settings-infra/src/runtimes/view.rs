use super::catalog::{RUNTIMES, Runtime, lookup};
use super::orchestrator::{OrchestratorRow, TemplateRow};
use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Document, Machine, WorkerTemplate};
use gatehouse_wire::RuntimeBackend;
use mochiba_webui_settings_core::navigation::Route;

#[component]
pub fn Runtimes(
    client: Client,
    is_admin: bool,
    route: Route,
    onnavigate: EventHandler<Route>,
) -> Element {
    let machine_api = client.clone();
    let mut machines = use_resource(move || {
        let api = machine_api.clone();
        async move { api.catalog_all::<Machine>("machines").await }
    });
    let template_api = client.clone();
    let mut templates = use_resource(move || {
        let api = template_api.clone();
        async move { api.worker_templates().await }
    });
    let data = machines.read();
    let rows = data.as_ref().and_then(|result| result.as_ref().ok());
    let template_data = templates.read();
    let template_rows = template_data
        .as_ref()
        .and_then(|result| result.as_ref().ok())
        .cloned()
        .unwrap_or_default();
    let is_loading = *machines.state().read() == UseResourceState::Pending;
    let selected = mochiba_webui_settings_core::record_page::selected_id(&route);
    rsx! {
        style { {include_str!("style.css")} }
        section { class: "runtime-page",
            div { class: "settings-heading",
                h2 { "Runtimes" }
                button {
                    disabled: is_loading,
                    onclick: move |_| {
                        machines.restart();
                        templates.restart();
                    },
                    "Refresh runtimes"
                }
            }
            p { class: "runtime-intro", "How orchestrators launch an agent harness. Runtime support is configured on each orchestrator; profiles choose what a session requests. Only orchestrators you can access are shown." }
            if is_loading { p { role: "status", "Refreshing orchestrator reports…" } }
            if let Some(Err(error)) = data.as_ref() {
                p { role: "alert", class: "error", "Could not load runtime reports: {error}" }
            }
            if let Some(id) = selected {
                if let Some(runtime) = lookup(id) {
                    RuntimeDetails {
                        runtime,
                        is_admin,
                        rows: rows.cloned(),
                        templates: template_rows.clone(),
                        onnavigate,
                    }
                } else {
                    p { role: "alert", "Runtime unavailable." }
                }
            } else {
                h3 { "Execution backends" }
                ul { class: "settings-list runtime-list",
                    for runtime in RUNTIMES.iter().filter(|runtime| runtime.backend.is_some()) {
                        RuntimeRow {
                            runtime,
                            rows: rows.cloned(),
                            templates: template_rows.clone(),
                            onnavigate,
                        }
                    }
                }
                if let Some(rows) = rows {
                    if rows.iter().any(|row| row.value.runtime_backend.is_none() && !row.value.is_revoked) {
                        details { class: "runtime-section",
                            summary { "Orchestrators without a runtime report" }
                            p { "These orchestrators have not reported their backend. Reconnect an updated orchestrator to populate its runtime; Gatehouse does not infer it from the profile." }
                            for row in rows.iter().filter(|row| row.value.runtime_backend.is_none() && !row.value.is_revoked) {
                                OrchestratorRow { machine: row.value.clone(), is_admin, onnavigate }
                            }
                        }
                    }
                }
                details { class: "runtime-section runtime-planned",
                    summary { "Planned runtimes" }
                    p { "These designs are not enabled for session launch." }
                    ul { class: "settings-list",
                        for runtime in RUNTIMES.iter().filter(|runtime| runtime.backend.is_none()) {
                            RuntimeRow { runtime, rows: None, templates: Vec::new(), onnavigate }
                        }
                    }
                }
                p { class: "runtime-footnote", "Need another runtime? Configure an orchestrator or on-demand template and connect it to Gatehouse. Runtime reports describe support, not a reservation of session capacity." }
            }
        }
    }
}

#[component]
fn RuntimeRow(
    runtime: &'static Runtime,
    rows: Option<Vec<Document<Machine>>>,
    templates: Vec<WorkerTemplate>,
    onnavigate: EventHandler<Route>,
) -> Element {
    let enrolled = rows.as_ref().map(|rows| {
        rows.iter()
            .filter(|row| !row.value.is_revoked && row.value.runtime_backend == runtime.backend)
            .count()
    });
    let template_count = matching_templates(&templates, runtime.backend).len();
    let status = runtime_row_status(runtime.backend, enrolled, template_count);
    rsx! {
        mochiba_webui_settings_core::record_page::RecordLink {
            title: runtime.name.to_owned(),
            subtitle: format!("{}\n{status}", runtime.summary),
            route: Route::Record {
                page: "runtimes".into(),
                id: runtime.id.into(),
            },
            onnavigate,
        }
    }
}

#[component]
fn RuntimeDetails(
    runtime: &'static Runtime,
    rows: Option<Vec<Document<Machine>>>,
    templates: Vec<WorkerTemplate>,
    is_admin: bool,
    onnavigate: EventHandler<Route>,
) -> Element {
    let matches = rows.as_ref().map(|rows| {
        rows.iter()
            .filter(|row| runtime.backend.is_some() && row.value.runtime_backend == runtime.backend)
            .collect::<Vec<_>>()
    });
    let template_matches = matching_templates(&templates, runtime.backend);
    rsx! {
        article { class: "runtime-detail",
            button {
                class: "subtle",
                onclick: move |_| onnavigate.call(Route::Page("runtimes".into())),
                "← All runtimes"
            }
            h3 { "{runtime.name}" }
            p { "{runtime.summary}" }
            dl { class: "record-details",
                dt { "Benefits" } dd { "{runtime.benefit}" }
                dt { "Capabilities and limits" } dd { "{runtime.boundary}" }
                dt { "Configuration" } dd { "{runtime.setup}" }
            }
            if runtime.backend.is_some() {
                h4 { "Supporting orchestrators" }
                p { "Backend and capabilities from the last authenticated report. Current profile permissions and runtime checks still apply when starting a session." }
                if let Some(matches) = matches {
                    if matches.is_empty() {
                        p { class: "settings-empty", "No connected record advertises this runtime yet." }
                    }
                    for row in matches {
                        OrchestratorRow { machine: row.value.clone(), is_admin, onnavigate }
                    }
                } else {
                    p { role: "status", "Orchestrator reports are unavailable. Use Refresh runtimes to retry." }
                }
                h4 { "On-demand orchestrator templates" }
                if template_matches.is_empty() {
                    p { class: "settings-empty", "No on-demand templates advertise this runtime." }
                } else {
                    for template in template_matches {
                        TemplateRow { template: template.clone(), is_admin, onnavigate }
                    }
                }
            } else {
                p { class: "runtime-footnote", "Planned runtime. No orchestrators can advertise this backend yet." }
            }
        }
    }
}

/// Format the availability line on a runtime list row, preserving E2E text invariants.
pub(super) fn runtime_row_status(
    backend: Option<RuntimeBackend>,
    enrolled: Option<usize>,
    template_count: usize,
) -> String {
    if backend.is_none() {
        return "Planned".into();
    }
    let Some(enrolled) = enrolled else {
        return "Report unavailable".into();
    };
    let templates_label = match template_count {
        0 => None,
        1 => Some("1 on-demand template".to_owned()),
        count => Some(format!("{count} on-demand templates")),
    };
    match (enrolled, templates_label) {
        (0, None) => "No orchestrators configured".into(),
        (0, Some(templates)) => templates,
        (1, None) => "1 orchestrator configured".into(),
        (1, Some(templates)) => format!("1 orchestrator configured · {templates}"),
        (count, None) => format!("{count} orchestrators configured"),
        (count, Some(templates)) => format!("{count} orchestrators configured · {templates}"),
    }
}

/// Filter on-demand orchestrator templates whose declared session runtime matches `backend`.
pub(super) fn matching_templates(
    templates: &[WorkerTemplate],
    backend: Option<RuntimeBackend>,
) -> Vec<&WorkerTemplate> {
    let Some(target) = backend else {
        return Vec::new();
    };
    templates
        .iter()
        .filter(|template| template.runtime_backend == Some(target))
        .collect()
}
