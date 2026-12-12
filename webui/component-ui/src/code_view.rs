use dioxus::prelude::*;

use crate::syntax::tokens_for_language;

/// Renders source text with line numbers, optional line-target highlight, and comment hooks.
#[component]
pub fn CodeView(
    text: String,
    #[props(default)] language: Option<String>,
    #[props(default)] view_id: Option<String>,
    #[props(default)] target_line: Option<u32>,
    #[props(default)] oncommentline: Option<EventHandler<u32>>,
) -> Element {
    let lang = language.as_deref().unwrap_or("");
    rsx! {
        pre { id: view_id, class: "code-view",
            for (index, line) in text.split('\n').enumerate() {
                {
                    let line_number = u32::try_from(index + 1).unwrap_or(u32::MAX);
                    let is_target = target_line == Some(line_number);
                    rsx! {
                        div {
                            key: "{line_number}",
                            class: if is_target { "code-line is-target-line" } else { "code-line" },
                            "data-line": "{line_number}",
                            span { class: "line-number", "{line_number}" }
                            if let Some(on_comment) = oncommentline {
                                button {
                                    r#type: "button",
                                    class: "line-comment-btn",
                                    title: "Comment on line {line_number}",
                                    aria_label: "Comment on line {line_number}",
                                    onclick: move |_| on_comment.call(line_number),
                                    "+"
                                }
                            }
                            code {
                                if line.is_empty() {
                                    "\u{200b}"
                                } else {
                                    for (class, token) in tokens_for_language(lang, line) {
                                        span { class, "{token}" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
