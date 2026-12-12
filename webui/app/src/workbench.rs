use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Document, Principal, SessionSummary};
use gatehouse_wire::SessionId;
use mochiba_webui_component_icons::{Glyph, Icon};
use mochiba_webui_component_workbench_chrome::{
    SessionOptions, TerminalDock, pty_unavailable_sessions, use_machines, use_sessions,
};
use mochiba_webui_provider_workbench::{effective_end_status, is_phone, navigation, session_label};

use crate::workbench_state::{WorkbenchContexts, use_workbench_contexts};

#[component]
#[allow(clippy::too_many_lines)]
pub fn Workbench(
    client: Client,
    principal: Principal,
    owner: crate::auth_owner::AuthOwner,
    generation: u64,
    on_logout: EventHandler<()>,
    on_reauthenticate: EventHandler<()>,
) -> Element {
    let actor_id = principal.actor_id;
    let WorkbenchContexts {
        mut drafts,
        workspace_state,
        requests,
        mut launch_preferences,
        background_launches,
        voice_triggers,
        mut terminals,
        endings,
        signed_out,
    } = use_workbench_contexts(actor_id);
    let mut completed_turn = use_signal(|| None::<(SessionId, u64)>);
    let mut selected = use_signal(navigation::current_session);
    let conversation =
        mochiba_webui_component_agent_switch::use_conversation(client.clone(), selected);
    let active_session = conversation
        .read()
        .as_ref()
        .map(|value| value.active_session_id)
        .or(selected());
    let is_switching = conversation
        .read()
        .as_ref()
        .is_some_and(|value| value.transition.is_some());
    let initial_settings = gatehouse_webui_settings::is_settings_location();
    let mut left = use_signal(move || !is_phone() && !initial_settings);
    let mut right = use_signal(|| false);
    let panel_sizes = mochiba_webui_component_panel_resize::use_panel_sizes();
    // Only the change to phone width closes the drawer: a phone resizes as its toolbar hides.
    let was_phone = use_hook(|| std::rc::Rc::new(std::cell::Cell::new(is_phone())));
    use_effect(move || {
        let _ = panel_sizes();
        let before = was_phone.replace(is_phone());
        if is_phone() && !before {
            left.set(false);
        }
    });
    let mut settings_menu_open = use_signal(|| false);
    let mut settings = use_signal(move || initial_settings);
    let was_settings = use_hook(|| std::rc::Rc::new(std::cell::Cell::new(initial_settings)));
    use_effect(move || {
        let now = settings();
        if !now {
            settings_menu_open.set(false);
        }
        let before = was_settings.replace(now);
        if now != before && !is_phone() {
            left.set(!now);
        }
    });
    use_effect(move || {
        if (selected().is_none() || settings()) && *right.peek() {
            right.set(false);
        }
    });
    // Read reactive signals inside the effect so navigation from `/` or session switches stay tracked.
    use_effect(move || {
        let current_active = conversation
            .read()
            .as_ref()
            .map(|value| value.active_session_id)
            .or(selected());
        if let Some(id) = current_active
            && workspace_state
                .read()
                .0
                .get(&id)
                .is_some_and(|ws| ws.pending_open_target.is_some() || ws.pending_diff.is_some())
            && !*right.peek()
        {
            right.set(true);
        }
    });
    let mut editing = use_signal(|| false);
    let (mut sessions, mut error) = use_sessions(client.clone(), on_reauthenticate);
    let machines = use_machines(client.clone(), sessions);
    let pty_unavailable = machines
        .read()
        .as_ref()
        .and_then(|res| res.as_ref().ok())
        .map(|rows| pty_unavailable_sessions(&sessions.read(), rows))
        .unwrap_or_default();
    let _history = use_hook(move || {
        std::rc::Rc::new(navigation::HistoryListener::new(move || {
            selected.set(navigation::current_session());
            settings.set(gatehouse_webui_settings::is_settings_location());
            editing.set(false);
            if is_phone() {
                left.set(false);
            }
        }))
    });
    let _sw_navigation = use_hook(move || {
        std::rc::Rc::new(crate::pwa::ServiceWorkerNavigationListener::new(
            move |url: String| {
                if let Some(id) = navigation::session_from_path(&url) {
                    selected.set(Some(id));
                    settings.set(false);
                    editing.set(false);
                    if is_phone() {
                        left.set(false);
                    }
                    if let Err(failure) = navigation::push_session(Some(id)) {
                        error.set(failure);
                    }
                } else if url == "/settings/me" {
                    if let Err(failure) = gatehouse_webui_settings::open_settings_page("me") {
                        error.set(failure);
                    }
                    settings.set(true);
                    editing.set(false);
                    if is_phone() {
                        left.set(false);
                    }
                } else if url == "/" {
                    selected.set(None);
                    settings.set(false);
                    editing.set(false);
                    if is_phone() {
                        left.set(false);
                    }
                    if let Err(failure) = navigation::push_session(None) {
                        error.set(failure);
                    }
                }
            },
        ))
    });

    let current = selected().and_then(|id| {
        sessions
            .read()
            .iter()
            .find(|row| row.value.id == id)
            .cloned()
    });
    let observed_end = current.as_ref().and_then(|row| row.value.end_status);
    let local_end = selected().and_then(|id| endings.read().get(&id).copied());
    let end_status = effective_end_status(observed_end, local_end);
    let has_workspace = selected().is_some() && !settings();
    let is_workspace_open = has_workspace && right();
    use_effect(move || {
        let mut ended = sessions()
            .into_iter()
            .filter(|row| row.value.end_status.is_some())
            .map(|row| row.value.id)
            .collect::<std::collections::BTreeSet<_>>();
        ended.extend(endings.read().keys().copied());
        if terminals.peek().0.keys().any(|id| ended.contains(id)) {
            terminals.write().0.retain(|id, _| !ended.contains(id));
        }
    });
    let title = current.as_ref().map_or_else(
        || {
            if selected().is_some() {
                "Session".into()
            } else {
                "New session".into()
            }
        },
        |row| session_label(&row.value),
    );
    let workspace_name = current
        .as_ref()
        .and_then(|row| {
            let value = &row.value;
            [
                Some(value.project.as_str()),
                value.workspace_label.as_deref(),
                value.workspace.trim_end_matches('/').rsplit('/').next(),
            ]
            .into_iter()
            .flatten()
            .find(|name| !name.is_empty() && *name != title)
        })
        .map(str::to_owned);
    rsx! {
        style {{include_str!("../assets/workbench.css")}{mochiba_webui_component_panel_resize::STYLE}{mochiba_webui_component_agent_switch::STYLE}{include_str!("../assets/conversation.css")}}
        div { style: panel_sizes().style(), class: if left() { "app workbench left-open" } else { "app workbench" },
            crate::workbench_topbar::WorkbenchTopbar {
                client: client.clone(), principal: principal.clone(), sessions, selected, active_session,
                end_status, is_switching, has_workspace, is_workspace_open, has_current_session: current.is_some(),
                title, workspace_name, left, right, settings, settings_menu_open, editing, error, terminals,
                pty_unavailable: pty_unavailable.clone(),
                workspace_state, completed_turn, requests, background_launches, voice_triggers,
            }
            if left() {
                crate::workbench_sidebar::SessionSidebar {
                    client: client.clone(), actor_id, signed_out: std::rc::Rc::clone(&signed_out),
                    owner: owner.clone(), generation, sessions, endings,
                    selected, left, settings, editing, error, on_logout,
                }
            }
            main { class: "workspace",
                if !error().is_empty() { p { class: "error banner", role: "alert", "{error}" } }
                if editing() {
                    for row in current.clone().into_iter() {
                        SessionOptions { key: "{row.id}-{row.revision}", end_status, client: client.clone(), row,
                            ondone: move |updated: Document<SessionSummary>| { if let Some(row) = sessions.write().iter_mut().find(|row| row.id == updated.id) { *row = updated; } editing.set(false); },
                            oncancel: move |()| editing.set(false),
                        }
                    }
                }
                if settings() {
                    gatehouse_webui_settings::Settings { client: client.clone(), principal: principal.clone(), menu_open: settings_menu_open }
                }
                for selection in [active_session] {
                    div { class: if settings() { "work-area panel-hidden" } else if is_workspace_open { "work-area right-open" } else { "work-area" },
                        section { class: "conversation",
                            if let Some(value) = conversation.read().as_ref() {
                                mochiba_webui_component_agent_switch::Transition { client: client.clone(), session: value.id, phase: value.transition.as_ref().map(|t| t.phase.clone()), failure: value.last_switch_error.clone() }
                                if value.children.len() > 1 {
                                    div { class: "conversation-history", details { summary { "Previous agents" }
                                        for child in value.children.iter().filter(|child| child.session_id != value.active_session_id) {
                                            details { key: "{child.session_id}", summary { "{child.target.harness} conversation" } mochiba_webui_component_transcript::Transcript { client: client.clone(), actor: principal.actor_id, session: child.session_id, harness: child.target.harness } }
                                        }
                                    } }
                                }
                            }
                            for id in selection.into_iter() {
                                mochiba_webui_component_transcript::Transcript { key: "{id}", client: client.clone(), actor: principal.actor_id, session: id, harness: sessions.read().iter().find(|row| row.value.id == id).map(|row| row.value.harness), oncompleted: move |sequence| completed_turn.set(Some((id, sequence))) }
                            }
                            if selection.is_none() {
                                div { class: "welcome", Icon { kind: Glyph::Brand } h1 { "What are we working on?" } p { "Choose a workspace and start typing, or open an empty session." } }
                            }
                            crate::workbench_background::BackgroundLaunchStrip {
                                launches: background_launches,
                                onopen: move |id| {
                                    selected.set(Some(id));
                                    settings.set(false);
                                    if let Err(failure) = navigation::push_session(Some(id)) { error.set(failure); }
                                },
                            }
                            for selection in [selection] {
                                mochiba_webui_component_composer::Composer { session_rows: sessions, key: "{selection:?}", is_visible: !settings(), is_switching, end_status, client: client.clone(), principal: principal.clone(), session: selection, on_started: move |id| { { let mut preferences = launch_preferences.write(); preferences.is_profile_explicit = false; preferences.approval_policy = None; } selected.set(Some(id)); if let Err(failure) = navigation::push_session(Some(id)) { error.set(failure); } } }
                            }
                            TerminalDock {
                                client: client.clone(), actor: principal.actor_id, session: selected(),
                                pty_unavailable: pty_unavailable.clone(),
                                oncontext: move |context: String| crate::workbench_focus::append_to_draft(&mut drafts.write(), selection, &context),
                            }
                        }
                        aside { id: "workspace-panel", class: if is_workspace_open { "detail-sidebar" } else { "detail-sidebar panel-hidden" }, aria_label: "Workspace details",
                            mochiba_webui_component_panel_resize::ResizeHandle { axis: mochiba_webui_component_panel_resize::Axis::Right }
                            for id in selection.into_iter() { mochiba_webui_component_files::Details { key: "{id}", client: client.clone(), actor: principal.actor_id, session: id, is_runtime_available: end_status.is_none(), is_admin: principal.is_admin, onopen_policy: move |policy_id: String| { if let Err(failure) = gatehouse_webui_settings::open_settings_page(&format!("networking/policy-{policy_id}")) { error.set(failure); } else { settings.set(true); } }, oncontext: move |context: String| { crate::workbench_focus::append_to_draft(&mut drafts.write(), Some(id), &context); if is_phone() { right.set(false); } } } }
                        }
                    }
                }
            }
        }
    }
}
