use dioxus::prelude::*;
use gatehouse_webui_api::{
    AgentTarget, ChildTarget, Client, Machine, Profile, WorkerTemplate, format_template_option,
};
use mochiba_webui_provider_workbench::WorkerTarget;

pub(super) fn encode_target(target: Option<&WorkerTarget>) -> String {
    match target {
        Some(WorkerTarget::Registered(id)) => format!("machine:{id}"),
        Some(WorkerTarget::OnDemand(id)) => format!("template:{id}"),
        None => String::new(),
    }
}

pub(super) fn decode_target(value: &str) -> Option<WorkerTarget> {
    if let Some(id) = value.strip_prefix("machine:").filter(|id| !id.is_empty()) {
        return Some(WorkerTarget::Registered(id.to_owned()));
    }
    if let Some(id) = value.strip_prefix("template:").filter(|id| !id.is_empty()) {
        return Some(WorkerTarget::OnDemand(id.to_owned()));
    }
    None
}

pub(super) fn build_child_target(
    selected: Option<WorkerTarget>,
    agent: Option<AgentTarget>,
    managed: bool,
    tree: &str,
    directory: &str,
) -> Option<ChildTarget> {
    let target = selected?;
    let agent = agent?;
    let is_on_demand = matches!(target, WorkerTarget::OnDemand(_));
    if !managed && !is_on_demand && directory.trim().is_empty() {
        return None;
    }
    let (machine_id, worker_template_id) = match target {
        WorkerTarget::Registered(id) => (Some(id), None),
        WorkerTarget::OnDemand(id) => (None, Some(id)),
    };
    let workspace_path = (!managed && !directory.trim().is_empty()).then(|| directory.to_owned());
    Some(ChildTarget {
        machine_id,
        worker_template_id,
        agent: Some(agent),
        workspace_id: (!tree.is_empty()).then(|| tree.to_owned()),
        workspace_path,
    })
}

#[component]
pub(super) fn TargetPicker(
    client: Client,
    profile: Profile,
    workers: Vec<Machine>,
    templates: Vec<WorkerTemplate>,
    original: AgentTarget,
    owner: gatehouse_wire::ActorId,
    initial_target: Option<WorkerTarget>,
    onchange: EventHandler<Option<ChildTarget>>,
) -> Element {
    let mut selected = use_signal(move || encode_target(initial_target.as_ref()));
    let mut harness = use_signal(|| original.harness.to_string());
    let mut account = use_signal(|| original.account_id.clone().unwrap_or_default());
    let default = use_signal(|| original.account_id.is_none());
    let mut model = use_signal(|| original.model.clone().unwrap_or_default());
    let models = use_signal(Vec::new);
    let refresh = use_signal(|| 0u32);
    let list_id = use_signal(|| format!("delegate-models-{}", gatehouse_wire::RequestId::new()));
    let valid = use_signal(|| false);
    let managed = profile.execution.is_worker_identity();
    let tree = use_signal(String::new);
    let mut directory = use_signal(String::new);

    let is_on_demand = matches!(decode_target(&selected()), Some(WorkerTarget::OnDemand(_)));

    use_effect(move || {
        let agent = harness().parse().ok().map(|harness| AgentTarget {
            harness,
            acp_agent_id: None,
            account_id: (!account().is_empty()).then_some(account()),
            model: (!model().is_empty()).then_some(model()),
        });
        let target = if valid() {
            build_child_target(
                decode_target(&selected()),
                agent,
                managed,
                &tree(),
                &directory(),
            )
        } else {
            None
        };
        onchange.call(target);
    });

    let tree_client = client.clone();
    rsx! {
        fieldset { class: "delegation-target",
            label { "Orchestrator"
                select {
                    value: selected(),
                    onchange: move |e| selected.set(e.value()),
                    option { value: "", "Choose an orchestrator or template" }
                    if !workers.is_empty() {
                        optgroup { label: "Registered orchestrators",
                            for worker in &workers {
                                option {
                                    key: "m-{worker.id}",
                                    value: "machine:{worker.id}",
                                    "{worker.id}"
                                }
                            }
                        }
                    }
                    if !templates.is_empty() {
                        optgroup { label: "On-demand orchestrator templates",
                            for tpl in &templates {
                                option {
                                    key: "t-{tpl.id}",
                                    value: "template:{tpl.id}",
                                    "{format_template_option(tpl)}"
                                }
                            }
                        }
                    }
                }
            }
            label { "Agent"
                select {
                    value: harness(),
                    onchange: move |e| {
                        harness.set(e.value());
                        account.set(String::new());
                        model.set(String::new());
                    },
                    for kind in &profile.harnesses {
                        option { value: "{kind}", "{kind}" }
                    }
                }
            }
            mochiba_webui_component_composer_controls::account_picker::AccountPicker {
                client,
                profile: Some(profile.id),
                refresh,
                harness: harness(),
                selected: account,
                runtime_default: default,
                models,
                model,
                is_valid: valid,
            }
            label { "Model"
                input {
                    list: list_id(),
                    maxlength: 256,
                    value: model,
                    oninput: move |e| model.set(e.value()),
                    placeholder: "Provider default",
                }
            }
            datalist { id: list_id(), for item in models() { option { value: item } } }
            if managed {
                super::WorktreePicker { client: tree_client.clone(), profile: profile.id, owner, selected: tree }
            }
            if !managed {
                label {
                    if is_on_demand { "Workspace directory (optional; defaults to profile root)" } else { "Separate workspace directory" }
                    input {
                        required: !is_on_demand,
                        value: directory,
                        oninput: move |e| directory.set(e.value()),
                    }
                }
            }
        }
    }
}
