//! Persistent status strip for workbench-owned background thread submissions.

use dioxus::prelude::*;
use gatehouse_wire::SessionId;
use mochiba_webui_provider_workbench::{BackgroundLaunchStatus, BackgroundLaunches};

#[component]
pub(crate) fn BackgroundLaunchStrip(
    launches: BackgroundLaunches,
    onopen: EventHandler<SessionId>,
) -> Element {
    let items = launches.items.read().clone();
    if items.is_empty() {
        return rsx! {};
    }
    rsx! {
        div { class: "background-launch-strip", role: "status", aria_label: "Background thread launches",
            for item in items {
                div { key: "{item.id}", class: "background-launch-item",
                    span { class: "background-launch-preview", title: "{item.preview}", "{item.preview}" }
                    match item.status {
                        BackgroundLaunchStatus::Launching => rsx! {
                            span { class: "background-launch-state is-pending", "Starting in background…" }
                        },
                        BackgroundLaunchStatus::Ready(session_id) => rsx! {
                            span { class: "background-launch-state is-ready", "Started" }
                            button {
                                r#type: "button",
                                class: "primary",
                                onclick: move |_| {
                                    launches.dismiss(item.id);
                                    onopen.call(session_id);
                                },
                                "Open"
                            }
                            button {
                                r#type: "button",
                                aria_label: "Dismiss notification",
                                onclick: move |_| launches.dismiss(item.id),
                                "×"
                            }
                        },
                        BackgroundLaunchStatus::Failed { session_id, message } => rsx! {
                            span { class: "background-launch-state is-failed", title: "{message}", "Failed: {message}" }
                            if let Some(id) = session_id {
                                button {
                                    r#type: "button",
                                    onclick: move |_| {
                                        launches.dismiss(item.id);
                                        onopen.call(id);
                                    },
                                    "Open"
                                }
                            }
                            button {
                                r#type: "button",
                                aria_label: "Dismiss error",
                                onclick: move |_| launches.dismiss(item.id),
                                "Dismiss"
                            }
                        },
                    }
                }
            }
        }
    }
}
