use super::notices::{LaunchNotices, format_context_label};
use crate::launch::{
    RuntimeAvailability, decode_agent_value, encode_agent_value, format_agent_display,
    unified_agent_options,
};
use crate::worker::WorkerTemplates;
use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{ActorId, ProfileId};
use mochiba_webui_component_composer_controls::{
    account_picker::AccountPicker,
    credential_picker::{Binding, CredentialPicker},
    launch_configuration::Catalogs,
};
use mochiba_webui_component_icons::{Glyph, Icon};
use mochiba_webui_component_workspace_picker::{WorkspaceCatalog, WorkspacePicker};

/// Integrated New-Session setup strip inside the composer card.
#[component]
pub(crate) fn LaunchBar(
    client: Client,
    actor_id: ActorId,
    catalogs: Catalogs,
    worker_templates: WorkerTemplates,
    catalogs_ready: bool,
    mut catalog_revision: Signal<u32>,
    workspace_catalog: WorkspaceCatalog,
    selected_profile: Option<gatehouse_webui_api::Profile>,
    mut profile_id: Signal<String>,
    mut is_profile_explicit: Signal<bool>,
    mut harness: Signal<String>,
    mut acp_agent_id: Signal<String>,
    workspace: Signal<String>,
    selected_worker: Signal<Option<(ProfileId, String)>>,
    account: Signal<String>,
    mut runtime_account_explicit: Signal<bool>,
    mut account_valid: Signal<bool>,
    account_profile: Option<ProfileId>,
    credentials: Signal<Vec<Binding>>,
    catalog_models: Signal<Vec<String>>,
    model: Signal<String>,
    is_default_unavailable: Signal<bool>,
    runtime_availability: RuntimeAvailability,
    capability_guidance: Option<&'static str>,
    busy: Signal<bool>,
    error: Signal<String>,
    on_open_empty: EventHandler<()>,
) -> Element {
    let templates = worker_templates
        .read()
        .as_ref()
        .and_then(|value| value.as_ref().ok())
        .cloned()
        .unwrap_or_default();
    let selected_profile_id = selected_profile.as_ref().map(|profile| profile.id);
    let selected_template = selected_profile_id.and_then(|pid| {
        selected_worker()
            .filter(|(worker_pid, _)| *worker_pid == pid)
            .and_then(|(_, name)| templates.iter().find(|row| row.id == name).cloned())
    });
    let machines = catalogs
        .read()
        .as_ref()
        .and_then(|result| result.as_ref().ok())
        .map(|(_, machines)| {
            machines
                .iter()
                .map(|row| row.value.clone())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let agent_label =
        format_agent_display(&harness(), &acp_agent_id(), selected_profile_id, &machines);
    let context_label = format_context_label(
        selected_profile.as_ref(),
        selected_template.as_ref(),
        &agent_label,
    );
    let is_acp = harness() == "acp";
    let agent_options = selected_profile
        .as_ref()
        .map(|profile| unified_agent_options(profile, &machines))
        .unwrap_or_default();
    let agent_select_value = encode_agent_value(&harness(), &acp_agent_id());
    let is_default_notice = is_default_unavailable() && !is_profile_explicit();
    let is_runtime_unavailable = runtime_availability == RuntimeAvailability::Unavailable;
    let is_on_demand_hint =
        runtime_availability == RuntimeAvailability::OnDemandOnly && selected_template.is_none();
    let is_profiles_empty = catalogs
        .read()
        .as_ref()
        .is_some_and(|value| matches!(value, Ok((profiles, _)) if profiles.is_empty()));
    let managed_profiles = catalogs
        .read()
        .as_ref()
        .and_then(|result| result.as_ref().ok())
        .map(|(profiles, _)| {
            gatehouse_webui_api::managed_workspace_profiles(profiles.iter().map(|row| &row.value))
        })
        .unwrap_or_default();

    rsx! {
        div { class: "composer-launch-bar",
            div { class: "composer-launch-row",
                details { class: "launch-context",
                    summary {
                        Icon { kind: Glyph::Context }
                        span { class: "launch-context-label", "{context_label}" }
                        if !is_acp && !account_valid() {
                            span { class: "context-attention", "Check account" }
                        } else if capability_guidance.is_some() {
                            span { class: "context-attention", "Isolation unavailable" }
                        }
                        Icon { kind: Glyph::Chevron }
                    }
                    div { class: "context-settings",
                        div { class: "session-config",
                            label {
                                "Profile"
                                select {
                                    aria_label: "Profile",
                                    value: profile_id,
                                    onchange: move |e| {
                                        is_profile_explicit.set(true);
                                        profile_id.set(e.value());
                                    },
                                    if catalogs.read().is_none() {
                                        option { value: profile_id(), selected: true, "Loading profiles…" }
                                    }
                                    if let Some(Ok((profiles, _))) = catalogs.read().as_ref() {
                                        if !profile_id().is_empty() && !profiles.iter().any(|row| row.id == profile_id()) {
                                            option { value: profile_id(), selected: true, disabled: true, "Selected profile unavailable" }
                                        }
                                        for row in profiles {
                                            option {
                                                key: "{row.id}",
                                                value: "{row.id}",
                                                selected: profile_id() == row.id,
                                                disabled: !row.value.enabled,
                                                "{row.value.name}"
                                            }
                                        }
                                    }
                                }
                            }
                            label {
                                "Agent"
                                select {
                                    aria_label: "Harness",
                                    value: "{agent_select_value}",
                                    onchange: move |e| {
                                        let (next_h, next_acp) = decode_agent_value(&e.value());
                                        let leaving_acp = harness() == "acp" && next_h != "acp";
                                        harness.set(next_h.clone());
                                        acp_agent_id.set(next_acp);
                                        if next_h == "acp" {
                                            runtime_account_explicit.set(true);
                                            account_valid.set(true);
                                        } else if leaving_acp {
                                            runtime_account_explicit.set(false);
                                            account_valid.set(false);
                                        }
                                    },
                                    for option in &agent_options {
                                        option {
                                            key: "{option.value}",
                                            value: "{option.value}",
                                            selected: agent_select_value == option.value,
                                            "{option.label}"
                                        }
                                    }
                                }
                            }
                            button {
                                r#type: "button",
                                disabled: busy() || !account_valid() || !catalogs_ready,
                                onclick: move |_| on_open_empty.call(()),
                                "Open empty session"
                            }
                            button {
                                r#type: "button",
                                title: "Refresh profiles, runtimes, accounts, and credentials",
                                onclick: move |_| catalog_revision += 1,
                                "Refresh setup"
                            }
                        }
                        if let Some(guidance) = capability_guidance {
                            p { class: "setup-notice", role: "status", "{guidance}" }
                        }
                        if let Some(profile) = selected_profile.as_ref() {
                            crate::worker::WorkerPicker {
                                templates: templates.clone(),
                                profile: profile.id,
                                selected: selected_worker,
                            }
                        }
                        if !is_acp {
                            AccountPicker {
                                client: client.clone(),
                                refresh: catalog_revision,
                                profile: account_profile,
                                harness: harness(),
                                selected: account,
                                runtime_default: runtime_account_explicit,
                                models: catalog_models,
                                model,
                                is_valid: account_valid,
                            }
                        }
                        if is_acp || account().is_empty() {
                            CredentialPicker {
                                client: client.clone(),
                                refresh: catalog_revision,
                                profile: selected_profile_id,
                                harness: harness(),
                                selected: credentials,
                            }
                        }
                    }
                }
                span { class: "composer-launch-sep", aria_hidden: true }
                WorkspacePicker {
                    client: client.clone(),
                    actor_id,
                    rows: workspace_catalog,
                    managed_profiles,
                    is_worker_identity: selected_profile
                        .as_ref()
                        .is_some_and(|profile| profile.execution.is_worker_identity()),
                    machines,
                    profile: selected_profile_id,
                    selected: workspace,
                    refresh: catalog_revision,
                }
            }
            LaunchNotices {
                is_default_notice,
                is_runtime_unavailable,
                is_on_demand_hint,
                is_profiles_empty,
                error,
            }
        }
    }
}
