//! Top navigation bar for `Workbench`: brand rail, breadcrumbs, palette, tools, and panel toggles.

use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Document, Principal, SessionEndStatus, SessionSummary};
use gatehouse_wire::SessionId;
use mochiba_webui_component_icons::{Glyph, Icon};
use mochiba_webui_component_requests::Requests;
use mochiba_webui_component_workbench_chrome::{Terminals, WorktreeSummary};
use mochiba_webui_provider_workbench::{
    BackgroundLaunches, VoiceTriggers, WorkspaceTab, Workspaces, is_phone, navigation,
};

#[component]
#[allow(clippy::too_many_lines)]
pub(crate) fn WorkbenchTopbar(
    client: Client,
    principal: Principal,
    sessions: Signal<Vec<Document<SessionSummary>>>,
    selected: Signal<Option<SessionId>>,
    active_session: Option<SessionId>,
    end_status: Option<SessionEndStatus>,
    is_switching: bool,
    has_workspace: bool,
    is_workspace_open: bool,
    has_current_session: bool,
    title: String,
    workspace_name: Option<String>,
    mut left: Signal<bool>,
    mut right: Signal<bool>,
    mut settings: Signal<bool>,
    mut settings_menu_open: Signal<bool>,
    mut editing: Signal<bool>,
    mut error: Signal<String>,
    mut terminals: Signal<Terminals>,
    pty_unavailable: std::collections::BTreeSet<SessionId>,
    workspace_state: Signal<Workspaces>,
    completed_turn: Signal<Option<(SessionId, u64)>>,
    requests: Signal<Requests>,
    background_launches: BackgroundLaunches,
    voice_triggers: VoiceTriggers,
) -> Element {
    rsx! {
        header { class: if is_workspace_open { "topbar workspace-open" } else { "topbar" },
            div { class: "brand-rail",
                a { class: "brand", href: "/", Icon { kind: Glyph::Brand } "mochiba" }
                button {
                    class: "icon-control",
                    title: "Toggle sessions",
                    aria_label: "Toggle sessions",
                    aria_expanded: left(),
                    onclick: move |_| left.toggle(),
                    Icon { kind: Glyph::Sessions }
                }
            }
            div { class: "workbench-header-content",
                if is_workspace_open {
                    button {
                        class: "workspace-back",
                        aria_label: "← Conversation",
                        title: "Back to conversation",
                        onclick: move |_| right.set(false),
                        Icon { kind: Glyph::Back }
                        "Conversation"
                    }
                }
                div { class: "thread-heading",
                    if !settings() && let Some(name) = workspace_name {
                        span { class: "thread-workspace", Icon { kind: Glyph::Context } "{name}" }
                        span { class: "breadcrumb-separator", aria_hidden: true, "/" }
                    }
                    if settings() {
                        h1 { class: "session-title", "Settings" }
                    } else {
                        span { class: "session-title", title: title.as_str(), "{title}" }
                    }
                }
                if has_workspace && !is_workspace_open && !is_phone() && !is_switching && end_status.is_none() && let Some(id) = active_session {
                    WorktreeSummary {
                        key: "worktree-{id}",
                        client: client.clone(),
                        actor: principal.actor_id,
                        session: id,
                        completed_turn,
                        onopen: move |()| {
                            let mut ws = workspace_state;
                            ws.write().0.entry(id).or_default().active = WorkspaceTab::Changes;
                            right.set(true);
                        },
                    }
                }
                if settings() {
                    button {
                        id: "settings-menu-toggle",
                        class: "settings-menu-toggle",
                        r#type: "button",
                        aria_label: "Settings pages",
                        aria_expanded: settings_menu_open(),
                        aria_controls: "settings-navigation",
                        onclick: move |_| {
                            settings_menu_open.toggle();
                            if settings_menu_open() {
                                spawn(async move {
                                    gloo_timers::future::TimeoutFuture::new(0).await;
                                    document::eval("(document.querySelector('#settings-navigation [aria-current=page]') ?? document.querySelector('#settings-navigation a'))?.focus()");
                                });
                            }
                        },
                        "Browse pages"
                        Icon { kind: Glyph::Chevron }
                    }
                }
                mochiba_webui_command_palette::CommandPalette {
                    client: client.clone(),
                    actor: principal.actor_id,
                    sessions,
                    onaction: {
                        let dispatch_client = client.clone();
                        move |action| {
                            crate::workbench_commands::execute_action(
                                crate::workbench_commands::WorkbenchDispatch {
                                    client: dispatch_client.clone(),
                                    actor: principal.actor_id,
                                    selected,
                                    active_session,
                                    end_status,
                                    is_switching,
                                    left,
                                    right,
                                    settings,
                                    editing,
                                    error,
                                    terminals,
                                    workspace_state,
                                    requests,
                                    background_launches,
                                    voice_triggers,
                                },
                                action,
                            );
                        }
                    },
                }
                if has_workspace && let Some(id) = active_session {
                    button {
                        class: "icon-control thread-tools-trigger",
                        id: "thread-tools-trigger",
                        r#type: "button",
                        title: "Conversation tools",
                        aria_label: "Conversation tools",
                        "popovertarget": "thread-tools",
                        Icon { kind: Glyph::More }
                    }
                    div { id: "thread-tools", class: "shell-popover thread-tools", "popover": "auto",
                        if has_current_session {
                            button {
                                r#type: "button",
                                "popovertarget": "thread-tools",
                                "popovertargetaction": "hide",
                                onclick: move |_| editing.toggle(),
                                "Session options"
                            }
                        }
                        mochiba_webui_component_session_tools::GoalPanel { key: "goal-{id}", client: client.clone(), session: id }
                        mochiba_webui_component_session_tools::DelegatedTasks { key: "tasks-{id}", client: client.clone(), session: id }
                    }
                }
                button {
                    class: "icon-control new-session",
                    title: "New session",
                    aria_label: "New session",
                    onclick: move |_| {
                        if is_phone() { left.set(false); }
                        let mut sel = selected;
                        sel.set(None);
                        settings.set(false);
                        editing.set(false);
                        if let Err(failure) = navigation::push_session(None) {
                            error.set(failure);
                        }
                    },
                    Icon { kind: Glyph::Compose }
                    span { class: "visually-hidden", "+ New" }
                }
                if !settings() && let Some(id) = selected() {
                    button {
                        class: if terminals.read().0.get(&id) == Some(&true) { "panel-toggle selected" } else { "panel-toggle" },
                        title: if end_status.is_some() {
                            "Start a new session to use terminals."
                        } else if pty_unavailable.contains(&id) {
                            "Terminal unavailable on this runtime"
                        } else {
                            "Toggle terminal"
                        },
                        disabled: end_status.is_some(),
                        aria_label: "Terminal",
                        aria_expanded: terminals.read().0.get(&id) == Some(&true),
                        onmousedown: move |event| {
                            if crate::workbench_focus::is_composer_focused() {
                                event.prevent_default();
                            }
                        },
                        onclick: move |_| {
                            if end_status.is_some() { return; }
                            settings.set(false);
                            if is_phone() { right.set(false); }
                            let mut terms = terminals.write();
                            let visible = terms.0.entry(id).or_default();
                            *visible = !*visible;
                        },
                        Icon { kind: Glyph::Terminal }
                        span { class: "visually-hidden", "Terminal" }
                    }
                }
                if !settings() {
                    button {
                        class: if is_workspace_open { "panel-toggle selected" } else { "panel-toggle" },
                        title: if has_workspace { "Toggle workspace" } else if end_status.is_some() { "Start a new session to explore its workspace files." } else { "Start a session to explore its files." },
                        disabled: !has_workspace,
                        aria_label: "Workspace",
                        aria_expanded: is_workspace_open,
                        onclick: move |_| { if has_workspace { right.toggle(); } },
                        Icon { kind: Glyph::Workspace }
                        span { class: "visually-hidden", "Workspace" }
                    }
                }
            }
        }
    }
}
