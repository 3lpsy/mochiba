//! Syntax-highlighted fenced code block with language badge, line numbers, and copy action.

use dioxus::prelude::*;

use crate::syntax::tokens_for_language;

/// Syntax-highlighted fenced code block with language badge, line numbers, and Copy button.
#[component]
pub fn CodeBlock(language: String, code: String) -> Element {
    let mut copied = use_signal(|| false);
    let badge = if language.is_empty() {
        "text".to_owned()
    } else {
        language.clone()
    };
    let copy_src = code.clone();

    rsx! {
        div { class: "md-code-block",
            div { class: "md-code-header",
                span { class: "md-code-lang", "{badge}" }
                button {
                    r#type: "button",
                    class: "md-code-copy",
                    onclick: move |_| {
                        copy_code(&copy_src);
                        copied.set(true);
                    },
                    if copied() { "Copied" } else { "Copy" }
                }
            }
            pre { class: "code-view",
                for (index, line) in code.lines().enumerate() {
                    div { class: "code-line", key: "{index}",
                        span { class: "line-number", "{index + 1}" }
                        code { class: "language-{badge}",
                            for (class, token) in tokens_for_language(&language, line) {
                                span { class, "{token}" }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn copy_code(text: &str) {
    let owned = text.to_owned();
    wasm_bindgen_futures::spawn_local(async move {
        if let Some(window) = web_sys::window() {
            let clipboard = window.navigator().clipboard();
            let _ = wasm_bindgen_futures::JsFuture::from(clipboard.write_text(&owned)).await;
        }
    });
}

#[cfg(not(target_arch = "wasm32"))]
fn copy_code(_text: &str) {}
