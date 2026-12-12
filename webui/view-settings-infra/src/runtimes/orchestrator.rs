use dioxus::prelude::*;
use gatehouse_webui_api::{
    Machine, WorkerTemplate, enforcement_scope_label, execution_mechanism_label,
    harness_identity_label, runtime_placement_label, worker_provisioner_label,
};
use gatehouse_wire::{EnforcementScope, ExecutionMechanism, HarnessIdentityMode, RuntimePlacement};
use mochiba_webui_settings_core::navigation::Route;

#[component]
pub(super) fn OrchestratorRow(
    machine: Machine,
    is_admin: bool,
    onnavigate: EventHandler<Route>,
) -> Element {
    let status = status(&machine, js_sys::Date::now() / 1000.0);
    let id = machine.id.clone();
    let label = format!(
        "Orchestrator {}",
        machine
            .id
            .chars()
            .rev()
            .take(8)
            .collect::<String>()
            .chars()
            .rev()
            .collect::<String>()
    );
    rsx! {
        section { class:"runtime-orchestrator", aria_label:label.clone(),
            div { class:"runtime-orchestrator-heading",
                if is_admin {
                    button {
                        class:"runtime-host-link",
                        title:machine.id.clone(),
                        onclick:move |_| onnavigate.call(Route::Record {
                            page:"machines".into(),
                            id:id.clone(),
                        }),
                        "{label} ›"
                    }
                } else {
                    strong { title:machine.id.clone(), "{label}" }
                }
                span { "{status}" }
            }
            p { "Configured session capacity: {machine.capacity}" }
            if let Some(report) = &machine.runtime_report {
                dl { class:"runtime-report-facts", aria_label:"Reported runtime metadata",
                    if let Some(placement) = report.placement {
                        div { class:"runtime-report-fact",
                            dt { "Placement" }
                            dd { {placement_label(placement)} }
                        }
                    }
                    if let Some(mechanism) = report.mechanism {
                        div { class:"runtime-report-fact",
                            dt { "Mechanism" }
                            dd { {mechanism_label(mechanism)} }
                        }
                    }
                    if let Some(identity) = report.identity_mode {
                        div { class:"runtime-report-fact",
                            dt { "Identity" }
                            dd { {identity_label(identity)} }
                        }
                    }
                    if let Some(scope) = report.enforcement_scope {
                        div { class:"runtime-report-fact",
                            dt { "Enforcement" }
                            dd { {scope_label(scope)} }
                        }
                    }
                }
                if !report.limitations.is_empty() {
                    ul { class:"runtime-limitations", aria_label:"Reported runtime limitations",
                        for note in &report.limitations {
                            li { "{note}" }
                        }
                    }
                }
            } else {
                p { class:"runtime-report-missing", "Placement, identity mode, and limitations were not included in the last report." }
            }
            div { class:"capabilities", aria_label:"Reported runtime capabilities",
                for capability in &machine.capabilities {
                    span { class:"capability", {mochiba_webui_settings_core::record_page::label(capability)} }
                }
                if machine.capabilities.is_empty() {
                    span { "No capabilities reported" }
                }
            }
        }
    }
}

pub(super) fn placement_label(placement: RuntimePlacement) -> &'static str {
    runtime_placement_label(placement)
}

#[component]
pub(super) fn TemplateRow(
    template: WorkerTemplate,
    is_admin: bool,
    onnavigate: EventHandler<Route>,
) -> Element {
    let ttl_minutes = template.lifetime_seconds.div_ceil(60);
    let capacity_ttl = if template.capacity == 1 {
        format!("1 session · {ttl_minutes}m TTL")
    } else {
        format!("{} sessions · {ttl_minutes}m TTL", template.capacity)
    };
    let description = template
        .description
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    rsx! {
        section { class: "runtime-template", aria_label: template.id.clone(),
            div { class: "runtime-orchestrator-heading",
                strong { "{template.id}" }
                if is_admin {
                    button {
                        class: "runtime-host-link",
                        onclick: move |_| onnavigate.call(Route::Page("machines".into())),
                        "Manage in Orchestrators ›"
                    }
                }
            }
            dl { class: "runtime-report-facts", aria_label: "On-demand template metadata",
                div { class: "runtime-report-fact",
                    dt { "Provisioned on" }
                    dd { "{worker_provisioner_label(&template)}" }
                }
                if let Some(placement) = template.placement {
                    div { class: "runtime-report-fact",
                        dt { "Placement" }
                        dd { {runtime_placement_label(placement)} }
                    }
                }
                div { class: "runtime-report-fact",
                    dt { "Capacity / TTL" }
                    dd { "{capacity_ttl}" }
                }
            }
            if let Some(text) = description {
                p { class: "runtime-template-desc", "{text}" }
            }
        }
    }
}

pub(super) fn mechanism_label(mechanism: ExecutionMechanism) -> &'static str {
    execution_mechanism_label(mechanism)
}

pub(super) fn identity_label(mode: HarnessIdentityMode) -> &'static str {
    harness_identity_label(mode)
}

pub(super) fn scope_label(scope: EnforcementScope) -> &'static str {
    enforcement_scope_label(scope)
}

fn status(machine: &Machine, now: f64) -> &'static str {
    if machine.is_revoked {
        "Revoked"
    } else if machine.is_draining {
        "Draining"
    } else if machine.last_heartbeat == 0 {
        "Awaiting first heartbeat"
    } else if u32::try_from(machine.last_heartbeat).is_ok_and(|seen| now - f64::from(seen) < 60.0) {
        "Seen within the last minute"
    } else {
        "No recent heartbeat"
    }
}
