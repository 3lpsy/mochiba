use dioxus::prelude::*;
use gatehouse_webui_api::{AgentSpawnedChildView, Client};
use gatehouse_wire::SessionId;
use serde::Deserialize;

use super::format::{is_terminal_child_status, short_session_id};

#[derive(Deserialize)]
struct EndAck {
    #[allow(dead_code)]
    session_id: SessionId,
}

#[component]
pub(super) fn ChildrenSection(
    client: Client,
    items: Vec<AgentSpawnedChildView>,
    onupdated: EventHandler<()>,
) -> Element {
    let mut stopping = use_signal(|| Option::<SessionId>::None);
    let mut error = use_signal(String::new);

    let stop_child = move |child_id: SessionId| {
        if stopping().is_some() {
            return;
        }
        stopping.set(Some(child_id));
        error.set(String::new());
        let api = client.clone();
        spawn(async move {
            match api
                .post::<EndAck>(&format!("/api/v1/sessions/{child_id}/end"), &())
                .await
            {
                Ok(_) => onupdated.call(()),
                Err(err) => error.set(err.to_string()),
            }
            stopping.set(None);
        });
    };

    rsx! {
        section { class: "at-section", aria_label: "Spawned child sessions",
            div { class: "at-section-head",
                h3 { "Spawned children ({items.len()})" }
            }
            if items.is_empty() {
                p { class: "at-muted", "No child sessions or JIT orchestrators spawned." }
            } else {
                ul { class: "at-list",
                    for child in &items {
                        {
                            let child_id = child.session_id;
                            let is_done = is_terminal_child_status(&child.status);
                            let is_stopping = stopping() == Some(child_id);
                            let mut do_stop = stop_child.clone();
                            let jit_detail = child.template_id.as_ref().map(|tpl| {
                                let backend = child.backend.as_deref().unwrap_or("jit");
                                let lease = child.lease_state.as_deref().unwrap_or("pending");
                                format!("JIT {tpl} ({backend}, {lease})")
                            });
                            rsx! {
                                li { key: "{child_id}",
                                    div { class: "at-list-main",
                                        a { href: "/sessions/{child_id}", title: "{child_id}",
                                            "{short_session_id(child_id)} · {child.harness}"
                                        }
                                        small {
                                            "{child.status} · depth {child.spawn_depth} · {child.machine_id}"
                                        }
                                        if let Some(detail) = jit_detail {
                                            small { "{detail}" }
                                        }
                                    }
                                    if !is_done {
                                        button {
                                            r#type: "button",
                                            class: "danger",
                                            disabled: is_stopping,
                                            onclick: move |_| do_stop(child_id),
                                            if is_stopping { "Stopping..." } else { "Stop" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if !error().is_empty() {
                p { class: "at-error", role: "alert", "{error}" }
            }
        }
    }
}
