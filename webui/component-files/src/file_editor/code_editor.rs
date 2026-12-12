//! Three-layer synchronized code editor: line gutter, highlighted backdrop, transparent textarea.

use dioxus::prelude::*;
use mochiba_webui_component_ui::tokens_for_language;
use wasm_bindgen::JsCast;

use super::autosave::{line_count, should_highlight_backdrop};

const EDITOR_LINE_HEIGHT_PX: i32 = 20;

#[component]
pub(super) fn CodeEditor(
    input_id: String,
    lang: Option<String>,
    target_line: Option<u32>,
    mut draft: Signal<String>,
    onedit: EventHandler<()>,
    oncommentline: EventHandler<u32>,
) -> Element {
    let text = draft();
    let total_lines = line_count(&text);
    let highlight = should_highlight_backdrop(&text);
    let lang_tag = lang.as_deref().unwrap_or("");
    let gutter_id = format!("{input_id}-gutter");
    let highlight_id = format!("{input_id}-highlight");

    let sync_input_id = input_id.clone();
    let sync_gutter_id = gutter_id.clone();
    let sync_highlight_id = highlight_id.clone();

    rsx! {
        div { class: "code-editor-shell",
            div {
                id: "{gutter_id}",
                class: "code-editor-gutter",
                aria_hidden: "false",
                for index in 0..total_lines {
                    {
                        let line_number = u32::try_from(index + 1).unwrap_or(u32::MAX);
                        let is_target = target_line == Some(line_number);
                        rsx! {
                            div {
                                key: "{line_number}",
                                class: if is_target { "code-editor-gutter-row is-target-line" } else { "code-editor-gutter-row" },
                                span { class: "code-editor-line-num", "{line_number}" }
                                button {
                                    r#type: "button",
                                    class: "line-comment-btn",
                                    title: "Comment on line {line_number}",
                                    aria_label: "Comment on line {line_number}",
                                    onclick: move |_| oncommentline.call(line_number),
                                    "+"
                                }
                            }
                        }
                    }
                }
            }
            div { class: "code-editor-stage",
                pre {
                    id: "{highlight_id}",
                    class: "code-editor-highlight",
                    "aria-hidden": "true",
                    if highlight {
                        for (index, line) in text.split('\n').enumerate() {
                            {
                                let line_number = u32::try_from(index + 1).unwrap_or(u32::MAX);
                                let is_target = target_line == Some(line_number);
                                rsx! {
                                    div {
                                        key: "{line_number}",
                                        class: if is_target { "code-editor-highlight-row is-target-line" } else { "code-editor-highlight-row" },
                                        if line.is_empty() {
                                            "\u{200b}"
                                        } else {
                                            for (class, token) in tokens_for_language(lang_tag, line) {
                                                span { class, "{token}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    } else {
                        for (index, line) in text.split('\n').enumerate() {
                            {
                                let line_number = u32::try_from(index + 1).unwrap_or(u32::MAX);
                                let is_target = target_line == Some(line_number);
                                rsx! {
                                    div {
                                        key: "{line_number}",
                                        class: if is_target { "code-editor-highlight-row is-target-line" } else { "code-editor-highlight-row" },
                                        if line.is_empty() { "\u{200b}" } else { "{line}" }
                                    }
                                }
                            }
                        }
                    }
                }
                textarea {
                    id: "{input_id}",
                    class: "code-editor-textarea code-input",
                    aria_label: "File contents",
                    spellcheck: false,
                    wrap: "off",
                    value: text,
                    oninput: move |event| {
                        draft.set(event.value());
                        onedit.call(());
                    },
                    onscroll: move |_| {
                        sync_scroll(&sync_input_id, &sync_gutter_id, &sync_highlight_id);
                    },
                }
            }
        }
    }
}

fn sync_scroll(input_id: &str, gutter_id: &str, highlight_id: &str) {
    let Some(doc) = web_sys::window().and_then(|window| window.document()) else {
        return;
    };
    let Some(textarea) = doc
        .get_element_by_id(input_id)
        .and_then(|el| el.dyn_into::<web_sys::HtmlTextAreaElement>().ok())
    else {
        return;
    };
    let top = textarea.scroll_top();
    let left = textarea.scroll_left();
    if let Some(gutter) = doc.get_element_by_id(gutter_id) {
        gutter.set_scroll_top(top);
    }
    if let Some(highlight) = doc.get_element_by_id(highlight_id) {
        highlight.set_scroll_top(top);
        highlight.set_scroll_left(left);
    }
}

/// Scrolls the `Edit` mode textarea, gutter, and highlight backdrop to a 1-based line number.
pub(super) fn scroll_editor_to_line(input_id: &str, line: u32) {
    let Some(doc) = web_sys::window().and_then(|window| window.document()) else {
        return;
    };
    let target_top = i32::try_from(line.saturating_sub(3))
        .unwrap_or(0)
        .saturating_mul(EDITOR_LINE_HEIGHT_PX);
    if let Some(textarea) = doc.get_element_by_id(input_id) {
        textarea.set_scroll_top(target_top);
    }
    let gutter_id = format!("{input_id}-gutter");
    let highlight_id = format!("{input_id}-highlight");
    sync_scroll(input_id, &gutter_id, &highlight_id);
}

/// Scrolls the `Source` mode `CodeView` container so the target line is centered in view.
pub(super) fn scroll_source_to_line(view_id: &str, line: u32) {
    let Some(doc) = web_sys::window().and_then(|window| window.document()) else {
        return;
    };
    let selector = format!("#{view_id} [data-line='{line}']");
    if let Some(row) = doc.query_selector(&selector).ok().flatten() {
        row.scroll_into_view();
    }
}
