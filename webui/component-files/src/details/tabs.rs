//! Workspace tab bar with keyboard navigation.

use dioxus::prelude::*;
use gatehouse_wire::SessionId;
use mochiba_webui_provider_workbench::{Document, WorkspaceTab};
use wasm_bindgen::JsCast;

#[component]
pub(super) fn WorkspaceTabBar(
    session: SessionId,
    is_runtime_available: bool,
    active: WorkspaceTab,
    documents: Vec<Document>,
    mut state: Signal<mochiba_webui_provider_workbench::Workspaces>,
) -> Element {
    let mut tabs = if is_runtime_available {
        vec![
            WorkspaceTab::Files,
            WorkspaceTab::Changes,
            WorkspaceTab::Usage,
            WorkspaceTab::Network,
            WorkspaceTab::Ide,
            WorkspaceTab::AgentTools,
            WorkspaceTab::Preview,
        ]
    } else {
        vec![
            WorkspaceTab::Files,
            WorkspaceTab::Changes,
            WorkspaceTab::Usage,
            WorkspaceTab::Network,
            WorkspaceTab::AgentTools,
        ]
    };
    tabs.extend(
        documents
            .iter()
            .map(|document| WorkspaceTab::File(document.file.path.clone())),
    );
    let active_keyboard = active.clone();

    rsx! {
        div {
            class: "tabs workspace-tabs",
            role: "tablist",
            aria_label: "Workspace views",
            onkeydown: move |event| {
                let index = tabs.iter().position(|tab| tab == &active_keyboard).unwrap_or(0);
                let next = match event.key() {
                    Key::ArrowRight => Some((index + 1) % tabs.len()),
                    Key::ArrowLeft => Some((index + tabs.len() - 1) % tabs.len()),
                    Key::Home => Some(0),
                    Key::End => Some(tabs.len() - 1),
                    _ => None,
                };
                if let Some(next) = next {
                    event.prevent_default();
                    let tab = tabs[next].clone();
                    {
                        let mut state = state.write();
                        let workspace = state.0.entry(session).or_default();
                        if tab == WorkspaceTab::Ide {
                            workspace.is_ide_open = true;
                        } else if tab == WorkspaceTab::Preview {
                            workspace.is_preview_open = true;
                        }
                        workspace.active = tab;
                    }
                    spawn(async move {
                        gloo_timers::future::TimeoutFuture::new(0).await;
                        if let Some(element) = web_sys::window()
                            .and_then(|window| window.document())
                            .and_then(|document| {
                                document
                                    .query_selector(".workspace-tabs button[aria-selected='true']")
                                    .ok()
                                    .flatten()
                            })
                            .and_then(|element| element.dyn_into::<web_sys::HtmlElement>().ok())
                        {
                            let _ = element.focus();
                        }
                    });
                }
            },
            for (tab, label) in [
                (WorkspaceTab::Files, "Files"),
                (WorkspaceTab::Changes, "Changes"),
                (WorkspaceTab::Usage, "Usage"),
                (WorkspaceTab::Network, "Network"),
                (WorkspaceTab::Ide, "IDE"),
                (WorkspaceTab::AgentTools, "Tools"),
                (WorkspaceTab::Preview, "Preview"),
            ] {
                button {
                    role: "tab",
                    disabled: !is_runtime_available
                        && matches!(tab, WorkspaceTab::Ide | WorkspaceTab::Preview),
                    tabindex: if active == tab { 0 } else { -1 },
                    aria_selected: active == tab,
                    class: if active == tab { "active" } else { "" },
                    onclick: move |_| {
                        let mut state = state.write();
                        let workspace = state.0.entry(session).or_default();
                        if tab == WorkspaceTab::Ide {
                            workspace.is_ide_open = true;
                        } else if tab == WorkspaceTab::Preview {
                            workspace.is_preview_open = true;
                        }
                        workspace.active = tab.clone();
                    },
                    "{label}"
                }
            }
            for document in &documents {
                button {
                    key: "{document.file.path}",
                    role: "tab",
                    tabindex: if active == WorkspaceTab::File(document.file.path.clone()) { 0 } else { -1 },
                    aria_selected: active == WorkspaceTab::File(document.file.path.clone()),
                    class: if active == WorkspaceTab::File(document.file.path.clone()) { "active" } else { "" },
                    title: "{document.file.path}",
                    onclick: {
                        let path = document.file.path.clone();
                        move |_| {
                            state.write().0.entry(session).or_default().active =
                                WorkspaceTab::File(path.clone());
                        }
                    },
                    "{document.file.path.rsplit('/').next().unwrap_or(&document.file.path)}"
                }
            }
        }
    }
}
