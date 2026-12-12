use crate::voice::{PendingControl, VoiceTurnContext, submit_voice_turn};
use dioxus::prelude::*;
use gatehouse_webui_api::{Client, SessionEndStatus};
use gatehouse_webui_model::DraftAttachment;
use gatehouse_wire::{ActorId, SessionId, VoiceCapabilities};
use mochiba_webui_composer_voice::{
    VoiceControl, VoiceConversationBar, VoiceConversationTrigger, VoiceSubmitRequest,
};
use mochiba_webui_provider_workbench::{VoicePreferences, VoiceTriggers};
use std::collections::BTreeMap;

/// Action-bar voice controls (one-shot dictation + hands-free conversation toggle).
#[component]
pub(crate) fn VoiceActions(
    client: Client,
    actor: ActorId,
    session: Option<SessionId>,
    is_visible: bool,
    is_switching: bool,
    end_status: Option<SessionEndStatus>,
    busy: Signal<bool>,
    attachments: Signal<Vec<DraftAttachment>>,
    model_pending: Signal<bool>,
    controls_pending: Signal<PendingControl>,
    mut text: Signal<String>,
    mut drafts: Signal<BTreeMap<Option<SessionId>, String>>,
    mut error: Signal<String>,
    mut conversation_session: Signal<Option<SessionId>>,
    capabilities: Option<VoiceCapabilities>,
) -> Element {
    let fallback_prefs = use_signal(VoicePreferences::load);
    let voice_prefs = try_use_context::<Signal<VoicePreferences>>().unwrap_or(fallback_prefs);
    let voice_triggers = try_use_context::<VoiceTriggers>();
    let is_conversation_enabled = capabilities
        .as_ref()
        .is_some_and(|caps| caps.conversation_mode);
    let is_active = session.is_some() && conversation_session() == session;
    let is_trigger_disabled = session.is_none() || !is_conversation_enabled;
    let mut seen_conversation_nonce =
        use_signal(|| voice_triggers.map_or(0, |t| *t.conversation_nonce.peek()));
    use_effect(use_reactive(
        (
            &is_trigger_disabled,
            &is_visible,
            &end_status,
            &is_switching,
            &session,
        ),
        move |(disabled, visible, ended, switching, current_session)| {
            let Some(triggers) = voice_triggers else {
                return;
            };
            let next = (triggers.conversation_nonce)();
            if next > *seen_conversation_nonce.peek() {
                seen_conversation_nonce.set(next);
                if !disabled && visible && ended.is_none() && !switching {
                    if *conversation_session.peek() == current_session {
                        conversation_session.set(None);
                    } else {
                        conversation_session.set(current_session);
                    }
                }
            }
        },
    ));
    let trigger_title = if session.is_none() {
        "Open a session to use voice conversation"
    } else if !is_conversation_enabled {
        "Voice conversation mode is disabled"
    } else if is_active {
        "Close voice conversation"
    } else {
        "Voice conversation mode"
    };

    if !is_visible || end_status.is_some() || is_switching {
        return rsx! {};
    }

    let dictation_client = client.clone();
    rsx! {
        if !busy() {
            VoiceControl {
                client: dictation_client.clone(),
                trigger_nonce: voice_triggers.map(|t| t.dictation_nonce),
                is_enabled: is_visible && end_status.is_none() && !is_switching,
                on_text: move |words: String| {
                    if voice_prefs.peek().auto_send_dictation
                        && let Some(id) = session
                    {
                        let ctx = VoiceTurnContext {
                            client: dictation_client.clone(),
                            actor,
                            session: id,
                            busy,
                            attachments,
                            model_pending,
                            controls_pending,
                            end_status,
                            is_switching,
                            error,
                        };
                        spawn(async move {
                            if let Err(reason) = submit_voice_turn(ctx, &words, None).await {
                                error.set(reason);
                            }
                        });
                        return;
                    }
                    let mut value = text();
                    if !value.is_empty() && !value.ends_with(char::is_whitespace) {
                        value.push(' ');
                    }
                    value.push_str(&words);
                    text.set(value.clone());
                    drafts.write().insert(session, value);
                },
            }
        }
        VoiceConversationTrigger {
            is_active,
            is_disabled: is_trigger_disabled,
            title: trigger_title.to_owned(),
            on_toggle: move |()| {
                if is_trigger_disabled {
                    return;
                }
                if conversation_session() == session {
                    conversation_session.set(None);
                } else {
                    conversation_session.set(session);
                }
            },
        }
    }
}

/// Conditionally mounts `VoiceConversationBar` above `.composer` outside `!busy()`.
#[component]
pub(crate) fn VoiceConversationSlot(
    client: Client,
    actor: ActorId,
    session: Option<SessionId>,
    is_visible: bool,
    is_switching: bool,
    end_status: Option<SessionEndStatus>,
    busy: Signal<bool>,
    attachments: Signal<Vec<DraftAttachment>>,
    model_pending: Signal<bool>,
    controls_pending: Signal<PendingControl>,
    error: Signal<String>,
    mut conversation_session: Signal<Option<SessionId>>,
    capabilities: Option<VoiceCapabilities>,
) -> Element {
    let Some(id) = session else {
        return rsx! {};
    };
    if conversation_session() != Some(id) || !is_visible || end_status.is_some() || is_switching {
        return rsx! {};
    }
    let submit_client = client.clone();
    rsx! {
        VoiceConversationBar {
            key: "voice-bar-{id}",
            client,
            session: id,
            capabilities: capabilities.unwrap_or_default(),
            on_submit: move |request: VoiceSubmitRequest| {
                let ctx = VoiceTurnContext {
                    client: submit_client.clone(),
                    actor,
                    session: id,
                    busy,
                    attachments,
                    model_pending,
                    controls_pending,
                    end_status,
                    is_switching,
                    error,
                };
                spawn(async move {
                    let outcome = submit_voice_turn(ctx, &request.text, Some(request.turn_id)).await;
                    (request.respond)(outcome);
                });
            },
            on_close: move |()| conversation_session.set(None),
        }
    }
}
