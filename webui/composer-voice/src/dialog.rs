use crate::capture::{Capture, SpeechEvent, is_available};
use dioxus::prelude::*;
use futures_util::StreamExt;
use gatehouse_webui_api::{Client, wire::MAX_TRANSCRIPT_BYTES};
use wasm_bindgen::JsCast;

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Ready,
    Starting,
    Listening,
    Finishing,
    Transcribing,
}

#[component]
pub(super) fn VoiceDialog(
    client: Client,
    on_text: EventHandler<String>,
    on_close: EventHandler<()>,
) -> Element {
    let mut phase = use_signal(|| Phase::Ready);
    let mut message = use_signal(String::new);
    let mut capture = use_signal(|| None::<Capture>);
    let capability_client = client.clone();
    let capability = use_resource(move || {
        let client = capability_client.clone();
        async move {
            client
                .voice_capabilities()
                .await
                .map(|v| v.server_transcription)
        }
    });
    let mut done = move |text: String| {
        let value = text.trim();
        if value.is_empty() || value.len() > MAX_TRANSCRIPT_BYTES {
            message.set("No usable speech was detected. Try again.".into());
            phase.set(Phase::Ready);
        } else {
            on_text.call(value.to_owned());
            on_close.call(());
        }
    };
    let events = use_coroutine(move |mut input: UnboundedReceiver<SpeechEvent>| {
        let client = client.clone();
        async move {
            while let Some(event) = input.next().await {
                match event {
                    SpeechEvent::Listening => {
                        phase.set(Phase::Listening);
                        message.set(String::new());
                    }
                    SpeechEvent::Preview(text) => message.set(text),
                    SpeechEvent::Finishing => phase.set(Phase::Finishing),
                    SpeechEvent::Text(text) => {
                        capture.set(None);
                        done(text);
                    }
                    SpeechEvent::Clip(clip) => {
                        capture.set(None);
                        phase.set(Phase::Transcribing);
                        if let Ok(result) = client.transcribe_voice(clip).await {
                            done(result.text);
                        } else {
                            phase.set(Phase::Ready);
                            message.set("Transcription failed. Try again when the speech service is available.".into());
                        }
                    }
                    SpeechEvent::Error(msg) => {
                        capture.set(None);
                        phase.set(Phase::Ready);
                        message.set(msg.into());
                    }
                }
            }
        }
    });
    let server = capability
        .read()
        .as_ref()
        .and_then(|r| r.as_ref().ok().copied());
    let available = server.is_some_and(is_available);
    let phase_value = phase();
    let status = match (phase_value, server) {
        (Phase::Ready | Phase::Listening, _) if !message.read().is_empty() => message(),
        (Phase::Ready, None) if capability.read().is_some() => "Could not load voice settings. Close and try again.".into(),
        (Phase::Ready, None) => "Checking voice settings…".into(),
        (Phase::Ready, _) if !available => "Dictation is unavailable in this browser. You can use your keyboard’s dictation in the message field.".into(),
        (Phase::Ready, Some(true)) => "Audio is sent to the transcription service configured for this Mochiba server.".into(),
        (Phase::Ready, Some(false)) => "Your browser’s speech service may process audio. The transcript goes into your draft.".into(),
        (Phase::Starting, _) => "Waiting for microphone access…".into(),
        (Phase::Listening, _) => "Listening. Speak your message, then stop to add it to your draft.".into(),
        (Phase::Finishing, _) => "Finishing the recording…".into(),
        (Phase::Transcribing, _) => "Transcribing your recording…".into(),
    };
    rsx! {
        dialog {
            class: "voice-dialog",
            id: "composer-voice-dialog",
            aria_labelledby: "composer-voice-title",
            onmounted: move |_| {
                if let Some(d) = element("composer-voice-dialog")
                    .and_then(|e| e.dyn_into::<web_sys::HtmlDialogElement>().ok())
                {
                    let _ = d.show_modal();
                }
            },
            oncancel: move |event| {
                event.prevent_default();
                on_close.call(());
            },
            h2 { id: "composer-voice-title", "Dictate a message" }
            p { class: "voice-status", role: "status", "{status}" }
            footer {
                button { r#type: "button", onclick: move |_| on_close.call(()), "Cancel" }
                if phase_value == Phase::Ready && server.is_some() && !available {
                    button {
                        r#type: "button",
                        class: "primary",
                        onclick: move |_| {
                            if let Some(d) = element("composer-voice-dialog")
                                .and_then(|e| e.dyn_into::<web_sys::HtmlDialogElement>().ok())
                            {
                                d.close();
                            }
                            on_close.call(());
                            if let Some(d) = element("composer-message")
                                .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok())
                            {
                                let _ = d.focus();
                            }
                        },
                        "Use keyboard"
                    }
                } else if phase_value == Phase::Ready {
                    button {
                        r#type: "button",
                        class: "primary",
                        disabled: !available,
                        onclick: move |_| {
                            if let Some(server) = server {
                                phase.set(Phase::Starting);
                                message.set(String::new());
                                capture.set(Some(Capture::new(server, move |event| events.send(event))));
                            }
                        },
                        "Start dictation"
                    }
                } else {
                    button {
                        r#type: "button",
                        class: "primary",
                        disabled: phase_value != Phase::Listening,
                        onclick: move |_| {
                            if let Some(c) = capture.peek().as_ref() {
                                c.stop();
                            }
                        },
                        "Stop dictation"
                    }
                }
            }
        }
    }
}
fn element(id: &str) -> Option<web_sys::Element> {
    web_sys::window()?.document()?.get_element_by_id(id)
}
