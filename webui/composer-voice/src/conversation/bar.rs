use super::runner::use_conversation_controller;
use super::settings_popover::VoiceSettingsPopover;
use super::types::{ConversationEvent, ConversationState, VoiceSubmitRequest};
use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{SessionId, VoiceCapabilities};
use mochiba_webui_provider_workbench::VoicePreferences;

const METER_BARS: [f32; 7] = [0.45, 0.72, 0.92, 1.0, 0.92, 0.72, 0.45];

/// Non-blocking hands-free voice conversation bar docked above the composer.
#[component]
pub fn VoiceConversationBar(
    client: Client,
    session: SessionId,
    capabilities: VoiceCapabilities,
    on_submit: EventHandler<VoiceSubmitRequest>,
    on_close: EventHandler<()>,
) -> Element {
    let fallback_prefs = use_signal(VoicePreferences::load);
    let prefs = try_use_context::<Signal<VoicePreferences>>().unwrap_or(fallback_prefs);
    let ctrl = use_conversation_controller(
        client,
        session,
        capabilities.clone(),
        prefs,
        on_submit,
        on_close,
    );
    let state = (ctrl.state)();
    let status = (ctrl.status)();
    let level = (ctrl.level)().clamp(0.0, 1.0);
    let is_muted = (ctrl.is_muted)();
    let is_ptt = prefs.read().push_to_talk;
    let is_error = matches!(state, ConversationState::Error(_));
    let state_class = match state {
        ConversationState::Listening => "is-listening",
        ConversationState::CapturingSpeech => "is-capturing",
        ConversationState::Transcribing => "is-transcribing",
        ConversationState::Thinking => "is-thinking",
        ConversationState::Speaking => "is-speaking",
        ConversationState::Muted => "is-muted",
        ConversationState::Error(_) => "is-error",
        ConversationState::Idle => "is-idle",
    };

    rsx! {
        div {
            id: "voice-conversation-bar",
            class: "voice-conversation-bar {state_class}",
            role: "region",
            aria_label: "Voice conversation",
            tabindex: "-1",
            div { class: "voice-bar-lead",
                span { class: "voice-state-badge", "{state.badge_label()}" }
                div {
                    class: "voice-meter",
                    aria_hidden: "true",
                    for (idx, weight) in METER_BARS.iter().enumerate() {
                        span {
                            key: "bar-{idx}",
                            class: "voice-meter-bar",
                            style: meter_bar_style(level, *weight, &state),
                        }
                    }
                }
                p {
                    class: "voice-bar-status",
                    role: if is_error { "alert" } else { "status" },
                    title: status.as_str(),
                    if status.is_empty() { "{state.badge_label()}" } else { "{status}" }
                }
            }
            div { class: "voice-bar-actions",
                if is_error {
                    button {
                        r#type: "button",
                        class: "voice-action primary",
                        onclick: move |_| ctrl.events.send(ConversationEvent::Retry),
                        "Retry"
                    }
                }
                if is_ptt && !is_muted && !is_error {
                    button {
                        r#type: "button",
                        class: if state == ConversationState::CapturingSpeech { "voice-action voice-ptt active" } else { "voice-action voice-ptt" },
                        onpointerdown: move |_| ctrl.events.send(ConversationEvent::PushToTalkDown),
                        onpointerup: move |_| ctrl.events.send(ConversationEvent::PushToTalkUp),
                        onpointercancel: move |_| ctrl.events.send(ConversationEvent::PushToTalkUp),
                        "Hold to talk"
                    }
                }
                button {
                    r#type: "button",
                    class: "voice-action",
                    disabled: !state.is_interruptible(),
                    title: "Interrupt (Space)",
                    onclick: move |_| ctrl.events.send(ConversationEvent::Interrupt),
                    "Interrupt"
                }
                button {
                    r#type: "button",
                    class: if is_muted { "voice-action active" } else { "voice-action" },
                    disabled: is_error,
                    aria_pressed: is_muted,
                    onclick: move |_| ctrl.events.send(ConversationEvent::ToggleMute),
                    if is_muted { "Unmute" } else { "Mute" }
                }
                button {
                    r#type: "button",
                    class: "voice-action voice-settings-trigger",
                    aria_label: "Voice settings",
                    title: "Voice settings",
                    "popovertarget": "voice-conversation-settings",
                    "Settings"
                }
                VoiceSettingsPopover { capabilities, prefs }
                button {
                    r#type: "button",
                    class: "voice-action voice-end",
                    title: "End voice conversation (Escape)",
                    onclick: move |_| {
                        ctrl.events.send(ConversationEvent::Stop);
                        on_close.call(());
                    },
                    "End"
                }
            }
        }
    }
}

fn meter_bar_style(level: f32, weight: f32, state: &ConversationState) -> String {
    let base = match state {
        ConversationState::CapturingSpeech | ConversationState::Speaking => {
            (0.22 + level * 0.78 * weight).clamp(0.18, 1.0)
        }
        ConversationState::Listening => (0.16 + level * 0.55 * weight).clamp(0.16, 0.85),
        ConversationState::Thinking | ConversationState::Transcribing => 0.28 * weight,
        _ => 0.14,
    };
    let pct = (base * 100.0).round();
    format!("height: {pct:.0}%")
}
