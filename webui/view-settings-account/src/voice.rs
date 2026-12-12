use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use mochiba_webui_provider_workbench::{
    MAX_SILENCE_TIMEOUT_MS, MAX_SPEECH_MS_UPPER, MAX_VAD_THRESHOLD, MAX_VOICE_SPEED,
    MIN_SILENCE_TIMEOUT_MS, MIN_SPEECH_MS_LOWER, MIN_VAD_THRESHOLD, MIN_VOICE_SPEED,
    VoicePreferences,
};

#[component]
pub(crate) fn VoiceSettings(client: Client) -> Element {
    let fallback = use_signal(VoicePreferences::load);
    let mut prefs = try_use_context::<Signal<VoicePreferences>>().unwrap_or(fallback);
    let api = client.clone();
    let capabilities = use_resource(move || {
        let api = api.clone();
        async move { api.voice_capabilities().await }
    });
    let current = prefs();
    let mut status = use_signal(String::new);

    let mut update = move |mutate: &dyn Fn(&mut VoicePreferences)| {
        let mut next = prefs.peek().clone();
        mutate(&mut next);
        let cleaned = next.sanitized();
        cleaned.save();
        prefs.set(cleaned);
        status.set("Saved in this browser.".into());
    };

    let resolved = capabilities
        .read()
        .as_ref()
        .and_then(|res| res.as_ref().ok().cloned());

    rsx! {
        section { class: "voice-settings",
            h3 { "Voice" }
            p { class: "muted", "Voice preferences are stored locally in this browser." }
            match &*capabilities.read_unchecked() {
                None => rsx! { p { role: "status", "Checking server voice capabilities..." } },
                Some(Err(err)) => rsx! { p { class: "error", role: "alert", "Could not load server voice capabilities: {err}" } },
                Some(Ok(caps)) => rsx! {
                    dl { class: "account-info voice-capabilities",
                        div {
                            dt { "Speech-to-text" }
                            dd { if caps.server_transcription { "Server endpoint" } else { "Browser fallback" } }
                        }
                        div {
                            dt { "Text-to-speech" }
                            dd { if caps.server_tts { "Server endpoint" } else { "Browser fallback" } }
                        }
                        div {
                            dt { "Conversation mode" }
                            dd { if caps.conversation_mode { "Enabled" } else { "Disabled" } }
                        }
                    }
                },
            }
            div { class: "voice-settings-grid",
                if let Some(caps) = resolved.as_ref() && caps.server_tts {
                    label {
                        "Voice"
                        select {
                            aria_label: "Voice",
                            value: current.voice.clone().unwrap_or_default(),
                            onchange: move |e| {
                                let val = e.value();
                                update(&|p| p.voice = (!val.is_empty()).then_some(val.clone()));
                            },
                            option { value: "", selected: current.voice.is_none(),
                                if let Some(def) = caps.default_tts_voice.as_deref() {
                                    "Server default ({def})"
                                } else {
                                    "Server default"
                                }
                            }
                            for voice in &caps.tts_voices {
                                option {
                                    key: "{voice}",
                                    value: "{voice}",
                                    selected: current.voice.as_deref() == Some(voice.as_str()),
                                    "{voice}"
                                }
                            }
                        }
                    }
                }
                label {
                    "Speaking speed ({current.speed:.2}x)"
                    input {
                        r#type: "range",
                        aria_label: "Speaking speed",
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
                label {
                    "Silence timeout ({current.silence_timeout_ms} ms)"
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
                label {
                    "Voice detection threshold ({current.vad_threshold:.3})"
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
                label {
                    "Minimum speech duration ({current.min_speech_ms} ms)"
                    input {
                        r#type: "range",
                        aria_label: "Minimum speech duration",
                        min: "{MIN_SPEECH_MS_LOWER}",
                        max: "{MAX_SPEECH_MS_UPPER}",
                        step: "20",
                        value: "{current.min_speech_ms}",
                        oninput: move |e| {
                            if let Ok(v) = e.value().parse::<u32>() {
                                update(&|p| p.min_speech_ms = v);
                            }
                        },
                    }
                }
            }
            div { class: "voice-settings-toggles",
                label { class: "choice-row",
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
                label { class: "choice-row",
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
                label { class: "choice-row",
                    input {
                        r#type: "checkbox",
                        checked: current.push_to_talk,
                        onchange: move |e| {
                            let checked = e.checked();
                            update(&|p| p.push_to_talk = checked);
                        },
                    }
                    span { "Push-to-talk mode" }
                }
            }
            div { class: "settings-actions",
                button {
                    r#type: "button",
                    onclick: move |_| {
                        let mut next = VoicePreferences::default();
                        next.reset();
                        next.save();
                        prefs.set(next);
                        status.set("Voice preferences reset to defaults.".into());
                    },
                    "Reset voice preferences"
                }
                if !status().is_empty() {
                    span { role: "status", "{status}" }
                }
            }
        }
    }
}
