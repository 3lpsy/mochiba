use crate::worker::WorkerTemplates;
use dioxus::prelude::*;
use gatehouse_webui_api::{Document, Machine, Profile, WorkerTemplate};
use mochiba_webui_component_composer_controls::launch_configuration::Catalogs;

/// Whether the selected profile has an enrolled orchestrator, only on-demand templates, or neither.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RuntimeAvailability {
    Available,
    OnDemandOnly,
    Unavailable,
}

/// Evaluates enrolled orchestrator and on-demand template availability for the selected profile.
pub(crate) fn runtime_availability(
    catalogs: Catalogs,
    worker_templates: WorkerTemplates,
    profile_id: &str,
) -> RuntimeAvailability {
    let read = catalogs.read();
    let Some(Ok((profiles, machines))) = read.as_ref() else {
        return RuntimeAvailability::Available;
    };
    let templates = worker_templates
        .read()
        .as_ref()
        .and_then(|value| value.as_ref().ok())
        .cloned()
        .unwrap_or_default();
    resolve_runtime_availability(profiles, machines, &templates, profile_id)
}

pub(super) fn resolve_runtime_availability(
    profiles: &[Document<Profile>],
    machines: &[Document<Machine>],
    templates: &[WorkerTemplate],
    profile_id: &str,
) -> RuntimeAvailability {
    let Some(profile) = profiles.iter().find(|profile| profile.id == profile_id) else {
        return RuntimeAvailability::Available;
    };
    let has_enrolled = machines.iter().any(|machine| {
        machine.value.profile_id == profile.value.id
            && !machine.value.is_revoked
            && !machine.value.is_draining
    });
    if has_enrolled {
        return RuntimeAvailability::Available;
    }
    let has_template = templates
        .iter()
        .any(|row| row.profile_id == profile.value.id);
    if has_template {
        RuntimeAvailability::OnDemandOnly
    } else {
        RuntimeAvailability::Unavailable
    }
}

/// Resolves the currently selected profile record from the loaded catalog.
pub(crate) fn selected_profile(catalogs: Catalogs, profile_id: &str) -> Option<Profile> {
    catalogs
        .read()
        .as_ref()
        .and_then(|value| value.as_ref().ok())
        .and_then(|(profiles, _)| {
            profiles
                .iter()
                .find(|row| row.id == profile_id)
                .map(|row| row.value.clone())
        })
}

/// Copies approval policies declared on the selected profile.
pub(crate) fn approval_policies(
    selected_profile: Option<&Profile>,
) -> Vec<gatehouse_wire::ApprovalPolicy> {
    selected_profile
        .map(|profile| profile.approval_policies.iter().copied().collect())
        .unwrap_or_default()
}

/// Collects skill IDs available for `@` mentions in the active or draft session.
pub(crate) fn mention_skills(
    session: Option<gatehouse_wire::SessionId>,
    selected_profile: Option<&Profile>,
    session_rows: Signal<Vec<Document<gatehouse_webui_api::SessionSummary>>>,
    catalogs: Catalogs,
) -> Vec<String> {
    match session {
        None => selected_profile
            .map(|p| p.skill_ids.iter().cloned().collect())
            .unwrap_or_default(),
        Some(id) => {
            let rows = session_rows.read();
            let profile = rows
                .iter()
                .find(|r| r.value.id == id)
                .map(|r| r.value.profile_id);
            catalogs
                .read()
                .as_ref()
                .and_then(|r| r.as_ref().ok())
                .and_then(|(profiles, _)| profiles.iter().find(|p| Some(p.value.id) == profile))
                .map(|p| p.value.skill_ids.iter().cloned().collect())
                .unwrap_or_default()
        }
    }
}

/// Holds the draft launch-bar signals initialized from and synced back to `LaunchPreferences`.
pub(crate) struct LaunchPrefSignals {
    pub account: Signal<String>,
    pub runtime_account_explicit: Signal<bool>,
    pub model: Signal<String>,
    pub workspace: Signal<String>,
    pub profile_id: Signal<String>,
    pub is_profile_explicit: Signal<bool>,
    pub approval_policy: Signal<Option<gatehouse_wire::ApprovalPolicy>>,
    pub harness: Signal<String>,
    pub acp_agent_id: Signal<String>,
}

/// Initializes launch-bar signals from workbench preferences and persists draft changes.
pub(crate) fn use_launch_pref_signals(
    session: Option<gatehouse_wire::SessionId>,
) -> LaunchPrefSignals {
    let mut preferences =
        use_context::<Signal<mochiba_webui_provider_workbench::LaunchPreferences>>();
    let account = use_signal(move || preferences.peek().account.clone());
    let runtime_account_explicit =
        use_signal(move || preferences.peek().is_runtime_account_explicit);
    let approval_policy = use_signal(move || preferences.peek().approval_policy);
    let model = use_signal(move || {
        if session.is_none() {
            preferences.peek().model.clone()
        } else {
            String::new()
        }
    });
    let workspace = use_signal(move || preferences.peek().workspace.clone());
    let profile_id = use_signal(move || preferences.peek().profile.clone());
    let is_profile_explicit = use_signal(move || preferences.peek().is_profile_explicit);
    let harness = use_signal(move || preferences.peek().harness.clone());
    let acp_agent_id = use_signal(move || preferences.peek().acp_agent_id.clone());
    use_effect(move || {
        if session.is_none() {
            preferences.set(mochiba_webui_provider_workbench::LaunchPreferences {
                account: account(),
                is_runtime_account_explicit: runtime_account_explicit(),
                model: model(),
                workspace: workspace(),
                profile: profile_id(),
                is_profile_explicit: is_profile_explicit(),
                approval_policy: approval_policy(),
                harness: harness(),
                acp_agent_id: acp_agent_id(),
            });
        }
    });
    LaunchPrefSignals {
        account,
        runtime_account_explicit,
        model,
        workspace,
        profile_id,
        is_profile_explicit,
        approval_policy,
        harness,
        acp_agent_id,
    }
}
