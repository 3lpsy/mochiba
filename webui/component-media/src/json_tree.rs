//! Recursive JSON tree node renderer with leaf-only copy serialization.

use dioxus::prelude::*;
use serde_json::Value;

#[allow(clippy::too_many_lines)]
pub(super) fn render_node(
    value: &Value,
    path: &str,
    key_label: Option<&str>,
    depth: usize,
    remaining: &mut usize,
    mut copied_note: Signal<String>,
) -> Element {
    if *remaining == 0 {
        return rsx! {};
    }
    *remaining -= 1;
    let path_owned = path.to_owned();

    match value {
        Value::Object(map) => {
            let mut children = Vec::new();
            for (k, v) in map {
                if *remaining == 0 {
                    break;
                }
                let child_path = format!("{path}.{k}");
                children.push(render_node(
                    v,
                    &child_path,
                    Some(k),
                    depth + 1,
                    remaining,
                    copied_note,
                ));
            }
            rsx! {
                details { class: "json-branch", open: depth < 2,
                    summary { class: "json-summary",
                        if let Some(k) = key_label {
                            span { class: "json-key", "\"{k}\"" }
                            span { class: "json-punct", ": " }
                        }
                        span { class: "json-meta", "{{{map.len()}}}" }
                        button {
                            r#type: "button",
                            class: "json-copy-btn",
                            title: "Copy JSON path",
                            onclick: move |evt| {
                                evt.stop_propagation();
                                copy_to_clipboard(&path_owned);
                                copied_note.set(format!("Copied {path_owned}"));
                            },
                            "Path"
                        }
                    }
                    div { class: "json-children",
                        for child in children {
                            {child}
                        }
                    }
                }
            }
        }
        Value::Array(items) => {
            let mut children = Vec::new();
            for (idx, item) in items.iter().enumerate() {
                if *remaining == 0 {
                    break;
                }
                let child_path = format!("{path}[{idx}]");
                let idx_label = idx.to_string();
                children.push(render_node(
                    item,
                    &child_path,
                    Some(&idx_label),
                    depth + 1,
                    remaining,
                    copied_note,
                ));
            }
            rsx! {
                details { class: "json-branch", open: depth < 2,
                    summary { class: "json-summary",
                        if let Some(k) = key_label {
                            span { class: "json-key", "{k}" }
                            span { class: "json-punct", ": " }
                        }
                        span { class: "json-meta", "[{items.len()}]" }
                        button {
                            r#type: "button",
                            class: "json-copy-btn",
                            title: "Copy JSON path",
                            onclick: move |evt| {
                                evt.stop_propagation();
                                copy_to_clipboard(&path_owned);
                                copied_note.set(format!("Copied {path_owned}"));
                            },
                            "Path"
                        }
                    }
                    div { class: "json-children",
                        for child in children {
                            {child}
                        }
                    }
                }
            }
        }
        scalar => {
            // Serialize only scalar leaves to avoid quadratic O(N * size) subtree serialization.
            let copy_val = serde_json::to_string(scalar).unwrap_or_default();
            let (class_name, formatted) = match scalar {
                Value::Null => ("json-null", "null".to_owned()),
                Value::Bool(b) => ("json-bool", b.to_string()),
                Value::Number(n) => ("json-number", n.to_string()),
                Value::String(s) => ("json-string", format!("\"{s}\"")),
                _ => ("", String::new()),
            };
            rsx! {
                div { class: "json-leaf",
                    if let Some(k) = key_label {
                        span { class: "json-key", "\"{k}\"" }
                        span { class: "json-punct", ": " }
                    }
                    span { class: "{class_name}", "{formatted}" }
                    button {
                        r#type: "button",
                        class: "json-copy-btn",
                        title: "Copy value",
                        onclick: move |_| {
                            copy_to_clipboard(&copy_val);
                            copied_note.set(format!("Copied {path_owned}"));
                        },
                        "Copy"
                    }
                }
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn copy_to_clipboard(text: &str) {
    let owned = text.to_owned();
    wasm_bindgen_futures::spawn_local(async move {
        if let Some(window) = web_sys::window() {
            let clipboard = window.navigator().clipboard();
            let _ = wasm_bindgen_futures::JsFuture::from(clipboard.write_text(&owned)).await;
        }
    });
}

#[cfg(not(target_arch = "wasm32"))]
fn copy_to_clipboard(_text: &str) {}
