//! Workspace details panel combining Files, Changes, Usage, IDE, Tools, Preview, and open file tabs.

use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{ActorId, FilesystemOperation, FilesystemResponse, NetworkAccess, SessionId};
use mochiba_webui_provider_workbench::WorkspaceTab;

use super::tabs::WorkspaceTabBar;

#[component]
pub fn Details(
    client: Client,
    actor: ActorId,
    session: SessionId,
    is_runtime_available: bool,
    #[props(default = false)] is_admin: bool,
    #[props(default)] onopen_policy: Option<EventHandler<String>>,
    oncontext: EventHandler<String>,
) -> Element {
    let mut state = use_context::<Signal<mochiba_webui_provider_workbench::Workspaces>>();
    let mut file_drafts = use_context::<Signal<mochiba_webui_provider_workbench::FileDraftStore>>();
    let network_filter = use_signal(mochiba_webui_component_egress_monitor::TrafficFilter::default);
    let session_policy_client = client.clone();
    let session_policy_res = use_resource(move || {
        let api = session_policy_client.clone();
        async move {
            api.session(session).await.ok().and_then(|doc| {
                match doc.value.start.request.options.runtime.network {
                    NetworkAccess::Policy { id, .. } => Some(id),
                    _ => None,
                }
            })
        }
    });
    let session_policy_id = session_policy_res.read().clone().flatten();
    let jump_client = client.clone();
    use_effect(move || {
        let pending = state
            .read()
            .0
            .get(&session)
            .and_then(|ws| ws.pending_open_target.clone());
        let Some(target) = pending else {
            return;
        };
        let already_open = state
            .read()
            .0
            .get(&session)
            .is_some_and(|ws| ws.documents.iter().any(|doc| doc.file.path == target.path));
        if let Some(ws) = state.write().0.get_mut(&session) {
            ws.pending_open_target = None;
            if already_open {
                ws.active = WorkspaceTab::File(target.path.clone());
                if let Some(line) = target.line {
                    ws.set_target_line(&target.path, line);
                }
            }
        }
        if already_open {
            return;
        }
        let target_path = target.path;
        let target_line = target.line;
        let api = jump_client.clone();
        spawn(async move {
            let can_write = if is_runtime_available {
                matches!(
                    mochiba_webui_provider_workbench::fs::request(
                        &api,
                        actor,
                        session,
                        String::new(),
                        FilesystemOperation::Capabilities,
                    )
                    .await,
                    Ok(FilesystemResponse::Capabilities {
                        is_write_supported: true,
                        ..
                    })
                )
            } else {
                false
            };
            if let Ok(doc) = crate::open::open_workspace_file(
                &api,
                actor,
                session,
                target_path.clone(),
                None,
                can_write,
            )
            .await
            {
                let mut guard = state.write();
                let ws = guard.0.entry(session).or_default();
                ws.open(doc);
                if let Some(line) = target_line {
                    ws.set_target_line(&target_path, line);
                }
            }
        });
    });

    let workspace = state.read().0.get(&session).cloned().unwrap_or_default();
    let active = if !is_runtime_available
        && matches!(workspace.active, WorkspaceTab::Ide | WorkspaceTab::Preview)
    {
        WorkspaceTab::Usage
    } else {
        workspace.active
    };
    rsx! {
        style { {mochiba_webui_component_changes::NAVIGATION_STYLE} }
        crate::workspace_header::WorkspaceHeader { client: client.clone(), actor, session }
        if !is_runtime_available {
            p {
                class: "setup-notice",
                role: "status",
                "Session ended. Retained files remain browseable read-only. Start a new session to edit files or use terminals."
            }
        }
        WorkspaceTabBar {
            session,
            is_runtime_available,
            active: active.clone(),
            documents: workspace.documents.clone(),
            state,
        }
        if is_runtime_available || active == WorkspaceTab::Files {
            div {
                class: if active == WorkspaceTab::Files { "workspace-view" } else { "workspace-view panel-hidden" },
                role: "tabpanel",
                aria_label: "Files",
                crate::files::Files {
                    client: client.clone(),
                    actor,
                    session,
                    is_runtime_available,
                    onopen: move |document| {
                        state.write().0.entry(session).or_default().open(document);
                    },
                    onrenamed: move |(old, new): (String, String)| {
                        state
                            .write()
                            .0
                            .entry(session)
                            .or_default()
                            .rename(session, &old, &new);
                        if file_drafts.write().rename(session, &old, &new) {
                            file_drafts.peek().save(actor);
                        }
                    },
                    ondeleted: move |removed: String| {
                        state.write().0.entry(session).or_default().close(&removed);
                        if file_drafts.write().remove_path_or_prefix(session, &removed) {
                            file_drafts.peek().save(actor);
                        }
                    },
                }
            }
        }
        if active == WorkspaceTab::Changes {
            div {
                class: "workspace-view changes-view",
                role: "tabpanel",
                aria_label: "Changes",
                mochiba_webui_component_changes::Changes {
                    client: client.clone(),
                    actor,
                    session,
                    oncontext,
                    is_runtime_available,
                    onopen: move |document| {
                        state.write().0.entry(session).or_default().open(document);
                    },
                }
            }
        }
        if active == WorkspaceTab::Usage {
            div {
                class: "workspace-view",
                role: "tabpanel",
                aria_label: "Usage",
                mochiba_webui_component_usage::Usage { client: client.clone(), session }
            }
        }
        if active == WorkspaceTab::Network {
            div {
                class: "workspace-view network-view",
                role: "tabpanel",
                aria_label: "Network",
                mochiba_webui_component_egress_monitor::EgressMonitorWorkbench {
                    scope: mochiba_webui_component_egress_monitor::EgressMonitorScope::Session(
                        session,
                    ),
                    client: Some(client.clone()),
                    is_admin,
                    is_runtime_available,
                    policy_id: session_policy_id.clone(),
                    on_open_policy: onopen_policy,
                    persisted_filter: Some(network_filter),
                }
            }
        }
        if active == WorkspaceTab::AgentTools {
            div {
                class: "workspace-view",
                role: "tabpanel",
                aria_label: "Tools",
                mochiba_webui_component_session_tools::agent_tools::AgentToolsPanel {
                    client: client.clone(),
                    session,
                    is_runtime_available,
                }
            }
        }
        for document in workspace.documents {
            div {
                key: "{document.file.path}",
                class: if active == WorkspaceTab::File(document.file.path.clone()) {
                    "workspace-view document-view"
                } else {
                    "workspace-view document-view panel-hidden"
                },
                role: "tabpanel",
                aria_label: "{document.file.path}",
                crate::file_editor::FileEditor {
                    client: client.clone(),
                    actor,
                    session,
                    file: document.file.clone(),
                    is_write_supported: is_runtime_available && document.is_write_supported,
                    target_line: workspace.open_target_lines.get(&document.file.path).copied(),
                    onclose: {
                        let path = document.file.path.clone();
                        move |()| state.write().0.entry(session).or_default().close(&path)
                    },
                    onsaved: move |file: mochiba_webui_provider_workbench::OpenFile| {
                        if let Some(document) = state
                            .write()
                            .0
                            .entry(session)
                            .or_default()
                            .documents
                            .iter_mut()
                            .find(|document| document.file.path == file.path)
                        {
                            document.file = file;
                        }
                    },
                    oncontext,
                }
            }
        }
        if is_runtime_available && workspace.is_ide_open {
            div {
                class: if active == WorkspaceTab::Ide { "workspace-view ide-view" } else { "workspace-view ide-view panel-hidden" },
                role: "tabpanel",
                aria_label: "IDE",
                crate::browser_editor::BrowserEditor {
                    client: client.clone(),
                    session,
                    onclose: move |()| {
                        let mut state = state.write();
                        let workspace = state.0.entry(session).or_default();
                        workspace.active = WorkspaceTab::Files;
                        workspace.is_ide_open = false;
                    },
                }
            }
        }
        if is_runtime_available && workspace.is_preview_open {
            div {
                class: if active == WorkspaceTab::Preview {
                    "workspace-view preview-view"
                } else {
                    "workspace-view preview-view panel-hidden"
                },
                role: "tabpanel",
                aria_label: "Preview",
                crate::browser_preview::BrowserPreview {
                    client,
                    session,
                    state,
                }
            }
        }
    }
}
