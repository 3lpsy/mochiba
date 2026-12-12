//! Collapsible JSON tree viewer with 2,000-node budget, memoized parse, and formatted view.

use dioxus::prelude::*;
use serde_json::Value;

use crate::json_tree::render_node;

pub const DEFAULT_JSON_NODE_BUDGET: usize = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JsonMode {
    Tree,
    Formatted,
    Source,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JsonNodeSummary {
    pub rendered: usize,
    pub is_truncated: bool,
}

/// Counts JSON nodes up to `budget` to enforce bounded DOM rendering.
pub fn count_json_nodes(value: &Value, budget: usize) -> JsonNodeSummary {
    let mut rendered = 0;
    let mut truncated = false;
    walk_count(value, budget, &mut rendered, &mut truncated);
    JsonNodeSummary {
        rendered,
        is_truncated: truncated,
    }
}

fn walk_count(value: &Value, budget: usize, rendered: &mut usize, truncated: &mut bool) {
    if *rendered >= budget {
        *truncated = true;
        return;
    }
    *rendered += 1;
    match value {
        Value::Array(items) => {
            for item in items {
                walk_count(item, budget, rendered, truncated);
                if *truncated {
                    return;
                }
            }
        }
        Value::Object(map) => {
            for val in map.values() {
                walk_count(val, budget, rendered, truncated);
                if *truncated {
                    return;
                }
            }
        }
        _ => {}
    }
}

/// Renders JSON with Tree, Formatted, and Source modes and a bounded recursive tree.
#[component]
pub fn JsonViewer(
    text: ReadSignal<String>,
    name: String,
    #[props(default)] hide_mode_tabs: bool,
) -> Element {
    let mut mode = use_signal(|| JsonMode::Tree);
    let mut budget = use_signal(|| DEFAULT_JSON_NODE_BUDGET);
    let copied_note = use_signal(String::new);

    let parsed = use_memo(move || serde_json::from_str::<Value>(&text.read()).ok());
    let parsed_ref = parsed.read();
    let Some(value) = parsed_ref.as_ref() else {
        let raw = text.read();
        return rsx! {
            div { class: "media-json-viewer",
                p { class: "muted", "Invalid JSON. Showing raw source." }
                pre { class: "media-source-pre", code { "{raw}" } }
            }
        };
    };

    let summary = count_json_nodes(value, budget());
    let pretty = if mode() == JsonMode::Formatted {
        serde_json::to_string_pretty(value).unwrap_or_else(|_| text.read().clone())
    } else {
        String::new()
    };

    let mut remaining = budget();
    let tree_el = if mode() == JsonMode::Tree || hide_mode_tabs {
        render_node(value, "$", None, 0, &mut remaining, copied_note)
    } else {
        rsx! {}
    };

    rsx! {
        div { class: "media-json-viewer",
            div { class: "media-toolbar",
                div { class: "media-toolbar-info",
                    span { class: "media-kind-badge", "JSON" }
                    span { class: "media-filename", title: "{name}", "{name}" }
                    span { class: "media-meta", "{summary.rendered} nodes" }
                    if !copied_note().is_empty() {
                        span { class: "media-copied-note", "{copied_note}" }
                    }
                }
                if !hide_mode_tabs {
                    div { class: "media-mode-tabs", role: "tablist", aria_label: "JSON view mode",
                        button {
                            r#type: "button",
                            role: "tab",
                            aria_selected: mode() == JsonMode::Tree,
                            class: if mode() == JsonMode::Tree { "active" } else { "" },
                            onclick: move |_| mode.set(JsonMode::Tree),
                            "Tree"
                        }
                        button {
                            r#type: "button",
                            role: "tab",
                            aria_selected: mode() == JsonMode::Formatted,
                            class: if mode() == JsonMode::Formatted { "active" } else { "" },
                            onclick: move |_| mode.set(JsonMode::Formatted),
                            "Formatted"
                        }
                        button {
                            r#type: "button",
                            role: "tab",
                            aria_selected: mode() == JsonMode::Source,
                            class: if mode() == JsonMode::Source { "active" } else { "" },
                            onclick: move |_| mode.set(JsonMode::Source),
                            "Source"
                        }
                    }
                }
            }
            if mode() == JsonMode::Tree || hide_mode_tabs {
                div { class: "json-tree",
                    {tree_el}
                    if summary.is_truncated {
                        div { class: "json-truncate-bar",
                            span { class: "muted", "Showing first {budget()} nodes." }
                            button {
                                r#type: "button",
                                onclick: move |_| budget.set(budget().saturating_add(DEFAULT_JSON_NODE_BUDGET)),
                                "Expand more"
                            }
                        }
                    }
                }
            } else if mode() == JsonMode::Formatted {
                pre { class: "media-source-pre", code { "{pretty}" } }
            } else {
                pre { class: "media-source-pre", code { "{text.read()}" } }
            }
        }
    }
}
