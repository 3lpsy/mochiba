use crate::voices::{BrowserVoice, BrowserVoicesSubscription, list_browser_voices};
use dioxus::prelude::*;
use gatehouse_wire::VoiceCapabilities;
use mochiba_webui_provider_workbench::{
    MAX_SILENCE_TIMEOUT_MS, MAX_VAD_THRESHOLD, MAX_VOICE_SPEED, MIN_SILENCE_TIMEOUT_MS,
    MIN_VAD_THRESHOLD, MIN_VOICE_SPEED, VoicePreferences,
};
use std::cell::RefCell;
use std::rc::Rc;

#[component]
pub(super) fn VoiceSettingsPopover(
    capabilities: VoiceCapabilities,
    mut prefs: Signal<VoicePreferences>,
) -> Element {
    let mut browser_voices = use_signal(Vec::<BrowserVoice>::new);
    let voice_sub = use_hook(|| {
        if capabilities.server_tts {
            Rc::new(RefCell::new(None))
        } else {
            let sub = BrowserVoicesSubscription::new(move |voices| {
                let mut voices_sig = browser_voices;
                voices_sig.set(voices);
            });
            Rc::new(RefCell::new(Some(sub)))
        }
    });
    let voice_sub_drop = voice_sub.clone();
    use_drop(move || {
        voice_sub_drop.borrow_mut().take();
    });
    let current = prefs();
    let mut update = move |mutate: &dyn Fn(&mut VoicePreferences)| {
        let mut next = prefs.peek().clone();
        mutate(&mut next);
        let sanitized = next.sanitized();
        sanitized.save();
        prefs.set(sanitized);
    };

    rsx! {
        div {
            id: "voice-conversation-settings",
            class: "shell-popover voice-settings-popover",
            "popover": "auto",
            role: "region",
            aria_label: "Voice conversation settings",
            ontoggle: move |_| {
                if !capabilities.server_tts {
                    browser_voices.set(list_browser_voices());
                }
            },
            div { class: "voice-popover-header",
                strong { "Voice settings" }
                span { class: "voice-engine-meta",
                    if capabilities.server_transcription { "Server STT" } else { "Browser STT" }
                    " · "
                    if capabilities.server_tts { "Server TTS" } else { "Browser TTS" }
                }
            }
            label { class: "voice-field",
                span { "Voice" }
                select {
                    aria_label: "Speech voice",
                    value: current.voice.clone().unwrap_or_default(),
                    onchange: move |e| {
                        let value = e.value();
                        update(&|p| p.voice = (!value.is_empty()).then_some(value.clone()));
                    },
                    option { value: "", selected: current.voice.is_none(),
                        if let Some(def) = capabilities.default_tts_voice.as_deref() {
                            "Default ({def})"
                        } else {
                            "System default"
                        }
                    }
                    if capabilities.server_tts {
                        for voice in &capabilities.tts_voices {
                            option {
                                key: "{voice}",
                                value: "{voice}",
                                selected: current.voice.as_deref() == Some(voice.as_str()),
                                "{voice}"
                            }
                        }
                    } else {
                        for voice in browser_voices.read().iter() {
                            option {
                                key: "{voice.uri}",
                                value: "{voice.uri}",
                                selected: current.voice.as_deref() == Some(voice.uri.as_str()),
                                if voice.lang.is_empty() {
                                    "{voice.name}"
                                } else {
                                    "{voice.name} ({voice.lang})"
                                }
                            }
                        }
                    }
                }
            }
            label { class: "voice-field",
                span {
                    "Speed "
                    strong { "{current.speed:.2}x" }
                }
                input {
                    r#type: "range",
                    aria_label: "Speech speed",
                    min: "{MIN_VOICE_SPEED}",
                    max: "{MAX_VOICE_SPEED}",
                    step: "0.05",
                    value: "{current.speed:.2}",
                    oninput: move |e| {
                        if let Ok(v) = e.value().parse::<f32>() {
                            update(&|p| p.speed = v);
                        }
                    },
                }
            }
            label { class: "voice-field",
                span {
                    "Silence timeout "
                    strong { "{current.silence_timeout_ms} ms" }
                }
                input {
                    r#type: "range",
                    aria_label: "Silence timeout",
                    min: "{MIN_SILENCE_TIMEOUT_MS}",
                    max: "{MAX_SILENCE_TIMEOUT_MS}",
                    step: "100",
                    value: "{current.silence_timeout_ms}",
                    oninput: move |e| {
                        if let Ok(v) = e.value().parse::<u32>() {
                            update(&|p| p.silence_timeout_ms = v);
                        }
                    },
                }
            }
            label { class: "voice-field",
                span {
                    "Mic sensitivity "
                    strong { "{current.vad_threshold:.3}" }
                }
                input {
                    r#type: "range",
                    aria_label: "Voice detection threshold",
                    min: "{MIN_VAD_THRESHOLD}",
                    max: "{MAX_VAD_THRESHOLD}",
                    step: "0.005",
                    value: "{current.vad_threshold:.3}",
                    oninput: move |e| {
                        if let Ok(v) = e.value().parse::<f32>() {
                            update(&|p| p.vad_threshold = v);
                        }
                    },
                }
            }
            label { class: "voice-toggle",
                input {
                    r#type: "checkbox",
                    checked: current.skip_code_blocks,
                    onchange: move |e| {
                        let checked = e.checked();
                        update(&|p| p.skip_code_blocks = checked);
                    },
                }
                span { "Skip code blocks when speaking" }
            }
            label { class: "voice-toggle",
                input {
                    r#type: "checkbox",
                    checked: current.auto_send_dictation,
                    onchange: move |e| {
                        let checked = e.checked();
                        update(&|p| p.auto_send_dictation = checked);
                    },
                }
                span { "Auto-send after dictation" }
            }
            label { class: "voice-toggle",
                input {
                    r#type: "checkbox",
                    checked: current.push_to_talk,
                    onchange: move |e| {
                        let checked = e.checked();
                        update(&|p| p.push_to_talk = checked);
                    },
                }
                span { "Push-to-talk (hold Space or button)" }
            }
            div { class: "voice-popover-footer",
                button {
                    r#type: "button",
                    onclick: move |_| {
                        let mut next = VoicePreferences::default();
                        next.reset();
                        next.save();
                        prefs.set(next);
                    },
                    "Reset defaults"
                }
            }
        }
    }
}
