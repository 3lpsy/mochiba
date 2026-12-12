use dioxus::prelude::*;
use gatehouse_webui_api::{
    Client, WorkerLeaseState, format_template_option, runtime_backend_label,
    runtime_placement_label, wire::ProfileId, worker_provisioner_label,
};
use uuid::Uuid;

#[component]
pub fn WorkerLaunch(
    client: Client,
    profile: Option<ProfileId>,
    onready: EventHandler<()>,
) -> Element {
    let template_client = client.clone();
    let templates = use_resource(move || {
        let client = template_client.clone();
        async move { client.worker_templates().await }
    });
    let mut selected = use_signal(String::new);
    let mut attempt = use_signal(|| None::<(String, Uuid)>);
    let mut busy = use_signal(|| false);
    let mut message = use_signal(String::new);
    let values = templates.read();
    let Some(Ok(rows)) = values.as_ref() else {
        return rsx! {};
    };
    let choices: Vec<_> = rows
        .iter()
        .filter(|row| profile.is_none_or(|id| id == row.profile_id))
        .collect();
    let Some(default) = choices.first().copied() else {
        return rsx! {};
    };
    let active = choices
        .iter()
        .copied()
        .find(|row| row.id == selected())
        .unwrap_or(default);
    let current = active.id.clone();
    let chosen = current.clone();
    let ttl_minutes = active.lifetime_seconds.div_ceil(60);
    let capacity_label = if active.capacity == 1 {
        format!("1 session · {ttl_minutes}m TTL")
    } else {
        format!("{} sessions · {ttl_minutes}m TTL", active.capacity)
    };
    let description = active
        .description
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());

    rsx! {
        section { class: "worker-launch",
            h3 { "On-demand orchestrators" }
            div { class: "worker-template",
                label {
                    "Template"
                    select {
                        value: current.clone(),
                        disabled: busy(),
                        onchange: move |ev| {
                            selected.set(ev.value());
                            message.set(String::new());
                        },
                        for item in &choices {
                            option {
                                key: "{item.id}",
                                value: "{item.id}",
                                selected: item.id == current,
                                {format_template_option(item)}
                            }
                        }
                    }
                }
                button {
                    disabled: busy(),
                    onclick: move |_| {
                        let name = chosen.clone();
                        let id = attempt
                            .peek()
                            .as_ref()
                            .filter(|(key, _)| key == &name)
                            .map_or_else(Uuid::now_v7, |(_, id)| *id);
                        attempt.set(Some((name.clone(), id)));
                        let api = client.clone();
                        busy.set(true);
                        message.set("Starting orchestrator…".into());
                        spawn(async move {
                            let result = async {
                                let mut lease = api.request_worker(id, name).await?;
                                loop {
                                    match lease.state {
                                        WorkerLeaseState::Ready => {
                                            onready.call(());
                                            message.set("Orchestrator ready.".into());
                                            attempt.set(None);
                                            break;
                                        }
                                        WorkerLeaseState::Releasing | WorkerLeaseState::Released => {
                                            message.set(
                                                "Orchestrator was released before it was ready."
                                                    .into(),
                                            );
                                            attempt.set(None);
                                            break;
                                        }
                                        WorkerLeaseState::Enrolling => {
                                            message.set(
                                                "Waiting for the orchestrator to connect…".into(),
                                            );
                                        }
                                        WorkerLeaseState::Provisioning => (),
                                    }
                                    gloo_timers::future::TimeoutFuture::new(2500).await;
                                    lease = api.worker(id).await?;
                                }
                                Ok::<(), gatehouse_webui_api::ApiError>(())
                            }
                            .await;
                            if let Err(error) = result {
                                message.set(error.to_string());
                            }
                            busy.set(false);
                        });
                    },
                    "Start orchestrator"
                }
            }
            dl { class: "worker-template-facts", aria_label: "Selected template details",
                div { class: "worker-template-fact",
                    dt { "Provisioned on" }
                    dd { "{worker_provisioner_label(active)}" }
                }
                div { class: "worker-template-fact",
                    dt { "Session runtime" }
                    dd { {active.runtime_backend.map_or("Unreported", runtime_backend_label)} }
                }
                if let Some(placement) = active.placement {
                    div { class: "worker-template-fact",
                        dt { "Placement" }
                        dd { {runtime_placement_label(placement)} }
                    }
                }
                div { class: "worker-template-fact",
                    dt { "Capacity / Lifetime" }
                    dd { "{capacity_label}" }
                }
            }
            if let Some(text) = description {
                p { class: "worker-template-desc", "{text}" }
            }
            if !message().is_empty() {
                p { role: "status", "{message}" }
            }
        }
    }
}
