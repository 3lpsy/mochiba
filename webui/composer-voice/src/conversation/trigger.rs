use dioxus::prelude::*;

/// Action bar button that toggles hands-free voice conversation mode.
#[component]
pub fn VoiceConversationTrigger(
    is_active: bool,
    is_disabled: bool,
    title: String,
    on_toggle: EventHandler<()>,
) -> Element {
    rsx! {
        button {
            class: if is_active { "voice-conversation-trigger active" } else { "voice-conversation-trigger" },
            r#type: "button",
            aria_label: "Voice conversation mode",
            aria_pressed: is_active,
            title: "{title}",
            disabled: is_disabled,
            onclick: move |_| on_toggle.call(()),
            svg {
                width: 17,
                height: 17,
                view_box: "0 0 24 24",
                fill: "none",
                stroke: "currentColor",
                stroke_width: 1.8,
                stroke_linecap: "round",
                "aria-hidden": "true",
                line { x1: 4, y1: 10, x2: 4, y2: 14 }
                line { x1: 8, y1: 6, x2: 8, y2: 18 }
                line { x1: 12, y1: 3, x2: 12, y2: 21 }
                line { x1: 16, y1: 7, x2: 16, y2: 17 }
                line { x1: 20, y1: 10, x2: 20, y2: 14 }
            }
        }
    }
}
