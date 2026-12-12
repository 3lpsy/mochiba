use dioxus::prelude::*;
use gatehouse_webui_api::{Client, SessionEndStatus};
use gatehouse_webui_model::{DraftAttachment, is_attachment_blocking_send};
use gatehouse_wire::{ActorId, CommandId, HarnessCommand, SessionId, TurnId, VoiceCapabilities};
use mochiba_webui_provider_workbench::PendingCommand;

pub(crate) type PendingControl = Option<(CommandId, HarnessCommand)>;

/// Shared composer guards needed to submit a spoken turn without touching drafts or retry state.
#[derive(Clone)]
pub(crate) struct VoiceTurnContext {
    pub client: Client,
    pub actor: ActorId,
    pub session: SessionId,
    pub busy: Signal<bool>,
    pub attachments: Signal<Vec<DraftAttachment>>,
    pub model_pending: Signal<bool>,
    pub controls_pending: Signal<PendingControl>,
    pub end_status: Option<SessionEndStatus>,
    pub is_switching: bool,
    pub error: Signal<String>,
}

/// Submits spoken text with a fresh local command so unsent typed drafts and retry IDs stay intact.
pub(crate) async fn submit_voice_turn(
    mut ctx: VoiceTurnContext,
    raw_text: &str,
    turn_id: Option<TurnId>,
) -> Result<TurnId, String> {
    if ctx.end_status.is_some() {
        return Err("This session has ended.".into());
    }
    if ctx.is_switching {
        return Err("Wait for the agent switch to finish.".into());
    }
    if (ctx.busy)() {
        return Err("Wait for the current message to finish sending.".into());
    }
    if is_attachment_blocking_send(&ctx.attachments.read()) {
        return Err("Wait for attachments to finish uploading.".into());
    }
    if (ctx.model_pending)() {
        return Err("Wait for the model change to be confirmed.".into());
    }
    if ctx.controls_pending.peek().is_some() {
        return Err("Wait for the agent to confirm controls.".into());
    }
    let trimmed = raw_text.trim();
    if trimmed.is_empty() {
        return Err("No speech to send.".into());
    }

    ctx.busy.set(true);
    ctx.error.set(String::new());
    let pending = PendingCommand {
        text: trimmed.to_owned(),
        images: Vec::new(),
        command_id: CommandId::new(),
        turn_id: turn_id.unwrap_or_default(),
    };
    let result =
        crate::send_message::send(&ctx.client, ctx.actor, ctx.session, &pending, &[]).await;
    ctx.busy.set(false);
    match result {
        Ok(()) => Ok(pending.turn_id),
        Err(failure) => Err(failure.to_string()),
    }
}

/// Tracks the session that opened voice conversation mode, closing cleanly on session switches.
pub(crate) fn use_voice_session(
    client: Client,
    is_visible: bool,
    end_status: Option<SessionEndStatus>,
    is_switching: bool,
    session: Option<SessionId>,
) -> (Signal<Option<SessionId>>, Option<VoiceCapabilities>) {
    let mut conversation_session = use_signal(|| None::<SessionId>);
    let voice_caps = use_resource(use_reactive!(|(is_visible)| {
        let client = client.clone();
        async move {
            if !is_visible {
                return Ok(VoiceCapabilities::default());
            }
            client.voice_capabilities().await
        }
    }));
    use_effect(use_reactive!(|(
        is_visible,
        end_status,
        is_switching,
        session,
    )| {
        let active = *conversation_session.peek();
        let is_session_mismatch = active.is_some() && active != session;
        if !is_visible
            || end_status.is_some()
            || is_switching
            || session.is_none()
            || is_session_mismatch
        {
            conversation_session.set(None);
        }
    }));
    let resolved = voice_caps
        .read()
        .as_ref()
        .and_then(|res| res.as_ref().ok().cloned());
    (conversation_session, resolved)
}
