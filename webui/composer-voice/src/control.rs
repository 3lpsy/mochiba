use crate::dialog::VoiceDialog;
use dioxus::prelude::*;
use gatehouse_webui_api::Client;

pub const STYLE: &str = include_str!("voice.css");

#[component]
pub fn VoiceControl(
    client: Client,
    on_text: EventHandler<String>,
    #[props(default)] trigger_nonce: Option<Signal<u64>>,
    #[props(default = true)] is_enabled: bool,
) -> Element {
    let mut opened = use_signal(|| false);
    let mut seen_nonce = use_signal(|| trigger_nonce.map_or(0, |sig| *sig.peek()));
    use_effect(use_reactive((&is_enabled,), move |(enabled,)| {
        if !enabled && *opened.peek() {
            opened.set(false);
        }
        let Some(nonce_signal) = trigger_nonce else {
            return;
        };
        let next = nonce_signal();
        if next > *seen_nonce.peek() {
            seen_nonce.set(next);
            if enabled {
                opened.toggle();
            }
        }
    }));
    rsx! {
        button {
            class: "voice-trigger",
            r#type: "button",
            aria_label: "Dictate a message",
            title: "Dictate a message",
            aria_haspopup: "dialog",
            onclick: move |_| opened.set(true),
            svg {
                width: 17,
                height: 17,
                view_box: "0 0 24 24",
                fill: "none",
                stroke: "currentColor",
                stroke_width: 1.7,
                "aria-hidden": "true",
                rect {
                    x: 9,
                    y: 2,
                    width: 6,
                    height: 13,
                    rx: 3,
                }
                path { d: "M5 10v2a7 7 0 0 0 14 0v-2M12 19v3m-4 0h8" }
            }
        }
        if opened() {
            VoiceDialog {
                client,
                on_text,
                on_close: move |()| opened.set(false),
            }
        }
    }
}
