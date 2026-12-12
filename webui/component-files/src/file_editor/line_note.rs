//! Inline line-comment composer for source and edit views, sending notes straight to chat draft.

use dioxus::prelude::*;

const MAX_LINE_NOTE_LEN: usize = 4_096;

#[component]
pub(super) fn LineNotePanel(
    path: String,
    line: u32,
    oncontext: EventHandler<String>,
    onclose: EventHandler<()>,
) -> Element {
    let mut note = use_signal(String::new);
    rsx! {
        section {
            class: "editor-line-note",
            aria_label: "Comment on {path}:{line}",
            onkeydown: move |event| {
                // Stop propagation so Escape closes only the note panel, never the file editor tab.
                if event.key() == Key::Escape {
                    event.prevent_default();
                    event.stop_propagation();
                    onclose.call(());
                }
            },
            label { "Comment on {path}:{line}"
                textarea {
                    value: note,
                    maxlength: MAX_LINE_NOTE_LEN,
                    rows: 2,
                    placeholder: "Add a review note for the agent…",
                    onmounted: move |event| {
                        spawn(async move {
                            let _ = event.set_focus(true).await;
                        });
                    },
                    oninput: move |event| note.set(event.value()),
                }
            }
            div { class: "editor-line-note-actions",
                button {
                    r#type: "button",
                    class: "primary",
                    disabled: note().trim().is_empty() || note().len() > MAX_LINE_NOTE_LEN,
                    onclick: move |_| {
                        let body = note().trim().to_owned();
                        onclose.call(());
                        oncontext.call(format!("{path}:{line}\n{body}"));
                    },
                    "Add to draft"
                }
                button {
                    r#type: "button",
                    onclick: move |_| onclose.call(()),
                    "Cancel"
                }
            }
        }
    }
}
