use dioxus::prelude::*;

/// Status announcement rendered only when non-empty.
#[component]
pub fn Notice(
    message: String,
    #[props(default = "settings-notice")] class: &'static str,
) -> Element {
    rsx! {
        if !message.is_empty() {
            p { role: "status", class, "{message}" }
        }
    }
}

/// Consistent empty-state message for lists and panels.
#[component]
pub fn EmptyState(
    message: String,
    #[props(default = "empty-small")] class: &'static str,
) -> Element {
    rsx! { p { class, "{message}" } }
}

/// Cancel trigger that asks for confirmation when a form has unsaved edits.
#[component]
pub fn CancelEdit(dirty: bool, disabled: bool, oncancel: EventHandler<()>) -> Element {
    let mut confirming = use_signal(|| false);
    rsx! {
        button {
            r#type: "button",
            disabled,
            onclick: move |_| {
                if dirty {
                    confirming.set(true);
                } else {
                    oncancel.call(());
                }
            },
            "Cancel"
        }
        if confirming() {
            div { class: "full discard-confirm", role: "alert",
                p { "Discard unsaved changes?" }
                button {
                    r#type: "button",
                    disabled,
                    onclick: move |_| oncancel.call(()),
                    "Discard changes"
                }
                button {
                    r#type: "button",
                    disabled,
                    onclick: move |_| confirming.set(false),
                    "Keep editing"
                }
            }
        }
    }
}
