//! Command palette and global keybinding action dispatcher for `Workbench`.

use dioxus::prelude::*;
use gatehouse_webui_api::{Client, SessionEndStatus};
use gatehouse_wire::{ActorId, ApprovalDecision, HarnessCommand, SessionId};
use mochiba_webui_command_palette::{Action, CommandId};
use mochiba_webui_component_requests::{RequestKind, Requests, in_flight_guard};
use mochiba_webui_component_workbench_chrome::Terminals;
use mochiba_webui_provider_workbench::{
    BackgroundLaunches, VoiceTriggers, WorkspaceTab, Workspaces, is_phone, navigation,
};

use crate::workbench_focus::{
    focus_active_terminal, focus_composer, focus_user_input_reply, is_composer_focused,
};

#[derive(Clone)]
pub(crate) struct WorkbenchDispatch {
    pub client: Client,
    pub actor: ActorId,
    pub selected: Signal<Option<SessionId>>,
    pub active_session: Option<SessionId>,
    pub end_status: Option<SessionEndStatus>,
    pub is_switching: bool,
    pub left: Signal<bool>,
    pub right: Signal<bool>,
    pub settings: Signal<bool>,
    pub editing: Signal<bool>,
    pub error: Signal<String>,
    pub terminals: Signal<Terminals>,
    pub workspace_state: Signal<Workspaces>,
    pub requests: Signal<Requests>,
    pub background_launches: BackgroundLaunches,
    pub voice_triggers: VoiceTriggers,
}

/// Executes a command palette or keybinding action against live workbench state.
pub(crate) fn execute_action(mut ctx: WorkbenchDispatch, action: Action) {
    ctx.editing.set(false);
    if is_phone() {
        ctx.left.set(false);
    }
    match action {
        Action::Session(id) => navigate_to_session(&mut ctx, Some(id)),
        Action::Command(command) => execute_command(&mut ctx, command),
        Action::SettingsPage(page) => {
            if let Err(failure) = gatehouse_webui_settings::open_settings_page(page) {
                ctx.error.set(failure);
            }
            ctx.settings.set(true);
        }
        Action::Notifications => {
            if let Err(failure) = gatehouse_webui_settings::open_settings_page("me") {
                ctx.error.set(failure);
            }
            ctx.settings.set(true);
            spawn(async move {
                gloo_timers::future::TimeoutFuture::new(40).await;
                document::eval(
                    "const el=document.getElementById('notification-settings');if(el){el.scrollIntoView({block:'start'});el.focus?.();}",
                );
            });
        }
    }
}

fn navigate_to_session(ctx: &mut WorkbenchDispatch, session: Option<SessionId>) {
    ctx.selected.set(session);
    ctx.settings.set(false);
    if let Err(failure) = navigation::push_session(session) {
        ctx.error.set(failure);
    }
}

fn open_workspace_tab(ctx: &mut WorkbenchDispatch, tab: WorkspaceTab) {
    let Some(id) = ctx.active_session else {
        return;
    };
    if (ctx.settings)() {
        ctx.settings.set(false);
    }
    if tab == WorkspaceTab::Ide && ctx.end_status.is_some() {
        return;
    }
    {
        let mut state = ctx.workspace_state.write();
        let ws = state.0.entry(id).or_default();
        if tab == WorkspaceTab::Ide {
            ws.is_ide_open = true;
        }
        ws.active = tab;
    }
    ctx.right.set(true);
}

fn execute_command(ctx: &mut WorkbenchDispatch, command: CommandId) {
    match command {
        CommandId::OpenPalette => {}
        CommandId::NewSession => navigate_to_session(ctx, None),
        CommandId::OpenSettings => {
            if let Err(failure) = gatehouse_webui_settings::open_settings() {
                ctx.error.set(failure);
            }
            ctx.settings.set(true);
        }
        CommandId::OpenKeybindings => {
            if let Err(failure) = gatehouse_webui_settings::open_settings_page("keybindings") {
                ctx.error.set(failure);
            }
            ctx.settings.set(true);
        }
        CommandId::ToggleSidebar => ctx.left.toggle(),
        CommandId::ToggleRightPanel => {
            if (ctx.selected)().is_some() && !(ctx.settings)() {
                ctx.right.toggle();
            }
        }
        CommandId::ToggleTerminal => {
            if ctx.end_status.is_some() || (ctx.settings)() {
                return;
            }
            let Some(id) = (ctx.selected)() else {
                return;
            };
            let keep_composer_focus = is_composer_focused();
            if is_phone() {
                ctx.right.set(false);
            }
            {
                let mut terminals = ctx.terminals.write();
                let visible = terminals.0.entry(id).or_default();
                *visible = !*visible;
            }
            if keep_composer_focus {
                spawn(async move {
                    gloo_timers::future::TimeoutFuture::new(0).await;
                    focus_composer();
                });
            }
        }
        CommandId::TabFiles => open_workspace_tab(ctx, WorkspaceTab::Files),
        CommandId::TabChanges | CommandId::OpenDiff => {
            open_workspace_tab(ctx, WorkspaceTab::Changes);
        }
        CommandId::TabUsage => open_workspace_tab(ctx, WorkspaceTab::Usage),
        CommandId::TabTools => open_workspace_tab(ctx, WorkspaceTab::AgentTools),
        CommandId::TabIde => open_workspace_tab(ctx, WorkspaceTab::Ide),
        CommandId::TabNetwork => open_workspace_tab(ctx, WorkspaceTab::Network),
        CommandId::FocusComposer => {
            if (ctx.settings)() {
                ctx.settings.set(false);
            }
            spawn(async move {
                gloo_timers::future::TimeoutFuture::new(0).await;
                focus_composer();
            });
        }
        CommandId::FocusTerminal => {
            if ctx.end_status.is_some() {
                return;
            }
            let Some(id) = (ctx.selected)() else {
                return;
            };
            if (ctx.settings)() {
                ctx.settings.set(false);
            }
            ctx.terminals.write().0.insert(id, true);
            spawn(async move {
                gloo_timers::future::TimeoutFuture::new(20).await;
                focus_active_terminal(id);
            });
        }
        CommandId::ToggleVoiceConversation => {
            if !(ctx.settings)() && ctx.end_status.is_none() && !ctx.is_switching {
                ctx.voice_triggers.trigger_conversation();
            }
        }
        CommandId::ToggleDictation => {
            if !(ctx.settings)() && ctx.end_status.is_none() && !ctx.is_switching {
                ctx.voice_triggers.trigger_dictation();
            }
        }
        CommandId::ApprovePendingRequest => approve_pending(ctx),
        CommandId::ToggleBackgroundSubmit => ctx.background_launches.is_background_mode.toggle(),
    }
}

fn approve_pending(ctx: &mut WorkbenchDispatch) {
    let Some(session_id) = ctx.active_session else {
        return;
    };
    let Some(request) = ctx.requests.read().first_unanswered_request(session_id) else {
        return;
    };
    let command = match request.kind {
        RequestKind::ToolApproval { .. } => HarnessCommand::RespondApproval {
            request_id: request.id,
            decision: ApprovalDecision::AllowOnce,
        },
        RequestKind::NetworkAccess { .. } => HarnessCommand::RespondNetworkPrompt {
            request_id: request.id,
            decision: ApprovalDecision::AllowOnce,
        },
        RequestKind::UserInput { .. } => {
            focus_user_input_reply(request.id);
            return;
        }
    };
    let Some(envelope) = ctx
        .requests
        .write()
        .try_begin_request(session_id, request.id, ctx.actor, command)
    else {
        return;
    };
    let client = ctx.client.clone();
    let mut requests = ctx.requests;
    let mut error = ctx.error;
    let guard = in_flight_guard(requests, session_id, request.id);
    spawn(async move {
        let guard = guard;
        match client.command(&envelope).await {
            Ok(_) => {
                guard.disarm();
                requests
                    .write()
                    .finish_request(session_id, request.id, Some("Allow once".into()));
            }
            Err(failure) => {
                guard.disarm();
                requests
                    .write()
                    .finish_request(session_id, request.id, None);
                error.set(failure.to_string());
            }
        }
    });
}
