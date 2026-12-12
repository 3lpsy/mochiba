use crate::{history::History, time, webhook_panel::WebhookPanel};
use dioxus::prelude::*;
use gatehouse_webui_api::{
    ApiError, Client, WorkerTemplate, runtime_backend_label, worker_provisioner_label,
};
use gatehouse_wire::RequestId;
use wire_workflows::{Workflow, WorkflowTarget};

#[derive(Clone, Copy)]
enum Action {
    Run,
    Pause,
    Archive,
}

#[component]
pub(crate) fn WorkflowRow(
    client: Client,
    item: Workflow,
    templates: Vec<WorkerTemplate>,
    writable: bool,
    onedit: EventHandler<Workflow>,
    onchange: EventHandler<()>,
) -> Element {
    let mut history = use_signal(|| false);
    let mut webhook = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(String::new);
    let mut request = use_signal(RequestId::new);
    let mut refresh = use_signal(|| 0u64);
    let api = client.clone();
    let id = item.id;
    let paused = item.is_paused;
    let archived = item.is_archived;
    let action = use_callback(move |action: Action| {
        if busy() {
            return;
        }
        busy.set(true);
        error.set(String::new());
        let api = api.clone();
        spawn(async move {
            let result = match action {
                Action::Run => api.run_workflow(id, request()).await.map(|_| ()),
                Action::Pause => api.pause_workflow(id, !paused).await.map(|_| ()),
                Action::Archive => api.archive_workflow(id, !archived).await.map(|_| ()),
            };
            match result {
                Ok(()) => {
                    if matches!(action, Action::Run) {
                        request.set(RequestId::new());
                        history.set(true);
                    }
                    refresh += 1;
                    onchange.call(());
                }
                Err(e) => {
                    if e != ApiError::Unavailable {
                        request.set(RequestId::new());
                    }
                    error.set(e.to_string());
                }
            }
            busy.set(false);
        });
    });
    let edit = item.clone();
    let state = if archived {
        "Archived"
    } else if paused {
        "Paused"
    } else if item.active_run.is_some() {
        "Running"
    } else {
        "Ready"
    };
    let target_label = target_summary(&item.definition.target, &templates);
    let cadence = time::cadence(item.definition.schedule.as_ref());
    rsx! {article{class:"workflow-record",
        header{
            h3{"{item.definition.name}"}
            div{class:"workflow-badges",
                if item.has_webhook { span{class:"workflow-badge webhook-active","Webhook active"} }
                span{class:"workflow-badge","{state}"}
            }
        }
        p{class:"workflow-meta","{item.definition.steps.len()} steps · {cadence}"
            if let Some(target) = &target_label { " · {target}" }
            if let Some(next)=item.next_at && !paused { " · Next {time::display(next)}" }}
        div{class:"workflow-actions",
            if !archived{
                button{disabled:!writable||paused||busy()||item.active_run.is_some(),onclick:move |_|action.call(Action::Run),"Run now"}
                button{disabled:busy()||(!writable&&paused),onclick:move |_|action.call(Action::Pause),if paused{"Resume"}else{"Pause"}}
                button{disabled:!writable||busy()||item.active_run.is_some(),onclick:move |_|onedit.call(edit.clone()),"Edit"}
            }
            button{aria_expanded:history(),onclick:move |_|history.toggle(),"Run history"}
            if !archived{
                button{aria_expanded:webhook(),onclick:move |_|webhook.toggle(),"Webhook"}
            }
            button{disabled:busy()||item.active_run.is_some(),onclick:move |_|action.call(Action::Archive),if archived{"Restore"}else{"Archive"}}
        }
        if !error().is_empty(){p{role:"alert","{error}"}}
        if webhook(){WebhookPanel{client:client.clone(),id,writable,onchange}}
        if history(){History{client,id,refresh:refresh(),onchange}}
    }}
}

fn target_summary(target: &WorkflowTarget, templates: &[WorkerTemplate]) -> Option<String> {
    let WorkflowTarget::WorkerTemplate { template_id } = target else {
        return None;
    };
    let detail = templates
        .iter()
        .find(|template| template.id == *template_id)
        .map(|template| {
            let provisioner = worker_provisioner_label(template);
            match template.runtime_backend {
                Some(runtime) => {
                    format!("{provisioner} · {} runtime", runtime_backend_label(runtime))
                }
                None => provisioner.into_owned(),
            }
        });
    Some(match detail {
        Some(detail) => format!("On-demand: {template_id} ({detail})"),
        None => format!("On-demand: {template_id}"),
    })
}

#[cfg(test)]
mod tests {
    use super::target_summary;
    use gatehouse_webui_api::{WorkerBackend, WorkerTemplate};
    use gatehouse_wire::{ProfileId, RuntimeBackend, RuntimePlacement};
    use wire_workflows::WorkflowTarget;

    #[test]
    fn target_summary_formats_on_demand_template_with_and_without_lookup() {
        let cases = [
            (
                "kvm-docker",
                WorkerBackend::Libvirt,
                None,
                RuntimeBackend::Docker,
                RuntimePlacement::VirtualMachine,
                "On-demand: kvm-docker (libvirt · Docker runtime)",
            ),
            (
                "docker-local",
                WorkerBackend::Docker,
                None,
                RuntimeBackend::Local,
                RuntimePlacement::SharedContainer,
                "On-demand: docker-local (Docker · Local runtime)",
            ),
            (
                "podman-local",
                WorkerBackend::Podman,
                None,
                RuntimeBackend::Local,
                RuntimePlacement::SharedContainer,
                "On-demand: podman-local (Podman · Local runtime)",
            ),
            (
                "ssh-linux-host",
                WorkerBackend::Ssh,
                None,
                RuntimeBackend::Local,
                RuntimePlacement::Host,
                "On-demand: ssh-linux-host (SSH · Local runtime)",
            ),
            (
                "proxmox-vm",
                WorkerBackend::External,
                Some("proxmox"),
                RuntimeBackend::Docker,
                RuntimePlacement::VirtualMachine,
                "On-demand: proxmox-vm (External (proxmox) · Docker runtime)",
            ),
            (
                "boat-microvm",
                WorkerBackend::Boat,
                None,
                RuntimeBackend::Local,
                RuntimePlacement::VirtualMachine,
                "On-demand: boat-microvm (boat.dev · Local runtime)",
            ),
        ];

        for (id, backend, display_provider, runtime, placement, expected) in cases {
            let template = WorkerTemplate {
                id: id.into(),
                profile_id: ProfileId::new(),
                backend,
                display_provider: display_provider.map(str::to_owned),
                capacity: 4,
                lifetime_seconds: 3_600,
                runtime_backend: Some(runtime),
                placement: Some(placement),
                description: None,
            };
            let target = WorkflowTarget::WorkerTemplate {
                template_id: id.into(),
            };
            assert_eq!(
                target_summary(&target, std::slice::from_ref(&template)).as_deref(),
                Some(expected)
            );
            assert_eq!(
                target_summary(&target, &[]).as_deref(),
                Some(format!("On-demand: {id}")).as_deref()
            );
            assert!(target_summary(&WorkflowTarget::FreshSession, &[template]).is_none());
        }
    }
}
