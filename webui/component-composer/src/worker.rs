use dioxus::prelude::*;
use gatehouse_webui_api::{
    ApiError, Client, WorkerTemplate, format_template_option, format_template_summary,
};
use gatehouse_wire::ProfileId;

pub use mochiba_webui_provider_workbench::WorkerTarget;

pub(crate) type WorkerTemplates = Resource<Result<Vec<WorkerTemplate>, ApiError>>;
pub(crate) type NetworkPolicies = Resource<
    Result<Vec<gatehouse_webui_api::Versioned<gatehouse_wire::NetworkPolicyDefinition>>, ApiError>,
>;

/// Load available on-demand orchestrator templates, refreshing when setup reloads.
pub(crate) fn use_worker_templates(client: Client, revision: Signal<u32>) -> WorkerTemplates {
    use_resource(move || {
        let api = client.clone();
        let _ = revision();
        async move { api.worker_templates().await }
    })
}

/// Load visible network policies for client-side TLS capability filtering.
pub(crate) fn use_network_policies(client: Client, revision: Signal<u32>) -> NetworkPolicies {
    use_resource(move || {
        let api = client.clone();
        let _ = revision();
        async move { api.network_policies().await }
    })
}

#[component]
pub fn WorkerPicker(
    templates: Vec<WorkerTemplate>,
    profile: ProfileId,
    mut selected: Signal<Option<(ProfileId, String)>>,
) -> Element {
    let choices = templates
        .iter()
        .filter(|row| row.profile_id == profile)
        .collect::<Vec<_>>();
    if choices.is_empty() {
        return rsx! {};
    }
    let value = selected()
        .filter(|(id, _)| *id == profile)
        .map(|(_, name)| name)
        .unwrap_or_default();
    let active = choices.iter().copied().find(|row| row.id == value);
    rsx! {
        label {
            "Orchestrator"
            select {
                value: value.clone(),
                onchange: move |e| {
                    let name = e.value();
                    selected.set((!name.is_empty()).then_some((profile, name)));
                },
                option { value: "", selected: value.is_empty(), "Enrolled orchestrator" }
                for row in &choices {
                    option {
                        value: "{row.id}",
                        key: "{row.id}",
                        selected: value == row.id,
                        {format_template_option(row)}
                    }
                }
            }
            if let Some(template) = active {
                small { class: "worker-picker-hint", {template_hint(template)} }
            }
        }
    }
}

fn template_hint(template: &WorkerTemplate) -> String {
    let summary = format_template_summary(template);
    match template
        .description
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(description) => format!("{summary} · {description}"),
        None => summary,
    }
}

#[cfg(test)]
pub fn select(
    actor: gatehouse_wire::ActorId,
    profiles: &[gatehouse_webui_api::Document<gatehouse_webui_api::Profile>],
    machines: &[gatehouse_webui_api::Document<gatehouse_webui_api::Machine>],
    selection: mochiba_webui_component_composer_controls::session_launch::Selection,
    workspace: &mochiba_webui_component_workspace_picker::LaunchWorkspace,
    template: Option<String>,
) -> Result<(WorkerTarget, gatehouse_wire::StartSessionEnvelope), String> {
    select_with_policies(
        actor, profiles, machines, None, selection, workspace, template,
    )
}

pub fn select_with_policies(
    actor: gatehouse_wire::ActorId,
    profiles: &[gatehouse_webui_api::Document<gatehouse_webui_api::Profile>],
    machines: &[gatehouse_webui_api::Document<gatehouse_webui_api::Machine>],
    policies: Option<&[gatehouse_webui_api::Versioned<gatehouse_wire::NetworkPolicyDefinition>]>,
    selection: mochiba_webui_component_composer_controls::session_launch::Selection,
    workspace: &mochiba_webui_component_workspace_picker::LaunchWorkspace,
    template: Option<String>,
) -> Result<(WorkerTarget, gatehouse_wire::StartSessionEnvelope), String> {
    if let Some(template) = template {
        if matches!(
            workspace,
            mochiba_webui_component_workspace_picker::LaunchWorkspace::Saved { .. }
        ) {
            return Err("Choose a scratch workspace or profile folder. This saved workspace already has an orchestrator placement.".into());
        }
        Ok((
            WorkerTarget::OnDemand(template),
            mochiba_webui_component_composer_controls::session_launch::build_request(
                actor, profiles, selection,
            )?,
        ))
    } else {
        let (id, envelope) =
            mochiba_webui_component_composer_controls::session_launch::build_with_policies(
                actor, profiles, machines, policies, selection,
            )?;
        Ok((WorkerTarget::Registered(id), envelope))
    }
}
