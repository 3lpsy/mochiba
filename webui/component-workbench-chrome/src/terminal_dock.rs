use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Document, Machine, SessionSummary};
use gatehouse_webui_terminal::SavedTerminals;
use gatehouse_wire::{ActorId, RuntimeCapability, SessionId};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, PartialEq, Default)]
pub struct Terminals(pub BTreeMap<SessionId, bool>);
impl Terminals {
    pub fn load(actor: ActorId) -> Self {
        Self(SavedTerminals::load(actor).sessions)
    }
}

/// Identifies sessions whose assigned orchestrator explicitly omits `RuntimeCapability::Pty`.
pub fn pty_unavailable_sessions(
    sessions: &[Document<SessionSummary>],
    machines: &[Document<Machine>],
) -> BTreeSet<SessionId> {
    sessions
        .iter()
        .filter(|row| {
            machines
                .iter()
                .find(|machine| machine.value.id == row.value.machine_id)
                .is_some_and(|machine| {
                    !machine.value.capabilities.contains(&RuntimeCapability::Pty)
                })
        })
        .map(|row| row.value.id)
        .collect()
}

#[component]
pub fn TerminalDock(
    client: Client,
    session: Option<SessionId>,
    actor: ActorId,
    #[props(default)] pty_unavailable: BTreeSet<SessionId>,
    #[props(default)] oncontext: EventHandler<String>,
) -> Element {
    let mut terminals = use_context::<Signal<Terminals>>();
    let mut font_size = use_signal(|| SavedTerminals::load(actor).font_size);
    use_effect(move || {
        SavedTerminals {
            sessions: terminals.read().0.clone(),
            font_size: font_size(),
        }
        .save(actor);
    });
    use_drop(move || SavedTerminals::clear(actor));
    let rows = terminals.read().0.clone();
    let is_visible = session.is_some_and(|id| rows.get(&id) == Some(&true));
    rsx! { div { id:"terminal-panel", class:if is_visible {"terminal-dock"}else{"terminal-dock panel-hidden"},
        mochiba_webui_component_panel_resize::ResizeHandle { axis:mochiba_webui_component_panel_resize::Axis::Terminal }
        for (id, visible) in rows {
            div { key:"{id}", "data-terminal-session":"{id}", class:if session==Some(id)&&visible {"terminal-drawer"}else{"terminal-drawer panel-hidden"},
                gatehouse_webui_terminal::TerminalWorkspace {
                    client: client.clone(),
                    session: id,
                    actor,
                    font_size: font_size(),
                    is_pty_supported: !pty_unavailable.contains(&id),
                    onfontchange: move |value| font_size.set(value),
                    onclose: move |()| { terminals.write().0.remove(&id); },
                    oncontext,
                }
            }
        }
    } }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gatehouse_wire::{HarnessKind, ProfileId, RuntimeBackend, ThreadSection};

    fn session_doc(id: SessionId, machine_id: &str) -> Document<SessionSummary> {
        Document {
            id: id.to_string(),
            revision: 1,
            value: SessionSummary {
                id,
                owner_id: ActorId::new(),
                machine_id: machine_id.to_owned(),
                profile_id: ProfileId::new(),
                harness: HarnessKind::Claude,
                workspace: "/workspace".to_owned(),
                workspace_label: None,
                status: "ready".to_owned(),
                last_sequence: 1,
                end_status: None,
                title: "Session".to_owned(),
                archived: false,
                section: ThreadSection::Active,
                project: String::new(),
                parent_session_id: None,
                spawn_depth: 0,
                spawned_by_agent: false,
            },
        }
    }

    fn machine_doc(id: &str, backend: RuntimeBackend, has_pty: bool) -> Document<Machine> {
        let mut capabilities = BTreeSet::from([RuntimeCapability::ProcessExecution]);
        if has_pty {
            capabilities.insert(RuntimeCapability::Pty);
        }
        Document {
            id: id.to_owned(),
            revision: 1,
            value: Machine {
                runtime_backend: Some(backend),
                runtime_report: None,
                id: id.to_owned(),
                profile_id: ProfileId::new(),
                is_revoked: false,
                is_draining: false,
                last_heartbeat: 100,
                capacity: 2,
                capabilities,
                workspace_git_origins: BTreeSet::new(),
                is_workspace_git_credentials_available: false,
                is_workspace_git_ssh_known_hosts_available: false,
                supports_staged_git_workspaces: true,
                shared_storage_ids: BTreeSet::new(),
                acp_agents: Vec::new(),
            },
        }
    }

    #[test]
    fn pty_unavailable_tracks_only_machines_missing_pty_capability() {
        let s_docker = SessionId::new();
        let s_k8s = SessionId::new();
        let s_no_pty = SessionId::new();
        let s_unknown = SessionId::new();
        let sessions = vec![
            session_doc(s_docker, "m-docker"),
            session_doc(s_k8s, "m-k8s"),
            session_doc(s_no_pty, "m-fc-nopty"),
            session_doc(s_unknown, "m-missing"),
        ];
        let machines = vec![
            machine_doc("m-docker", RuntimeBackend::Docker, true),
            machine_doc("m-k8s", RuntimeBackend::Kubernetes, true),
            machine_doc("m-fc-nopty", RuntimeBackend::Firecracker, false),
        ];
        let unavailable = pty_unavailable_sessions(&sessions, &machines);
        assert!(!unavailable.contains(&s_docker));
        assert!(!unavailable.contains(&s_k8s));
        assert!(unavailable.contains(&s_no_pty));
        assert!(!unavailable.contains(&s_unknown));
    }
}
