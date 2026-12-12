use dioxus::prelude::*;
use gatehouse_wire::RequestId;
use wasm_bindgen::JsCast;

use crate::selection::{focus_composer, format_terminal_selection, screen_selection};

#[component]
pub(crate) fn KeyboardScreen(
    terminal_id: RequestId,
    tab_number: usize,
    pane_number: usize,
    total_panes: usize,
    is_connected: bool,
    rows: Vec<Vec<crate::screen::Span>>,
    onbytes: EventHandler<Vec<u8>>,
    onerror: EventHandler<String>,
    oncontext: EventHandler<String>,
) -> Element {
    let mut composing = use_signal(|| false);
    let field_id = format!("terminal-input-{terminal_id}");
    let focus_id = field_id.clone();
    let input_id = field_id.clone();
    let composition_id = field_id.clone();
    rsx! {
        style { {".terminal-keyboard:focus-within .terminal-screen{outline:1px solid #a5b9ff;outline-offset:-1px}"} }
        div { class: "terminal-keyboard", style: "position:relative",
            onkeydown: move |event| {
                if composing() || event.is_composing() {
                    return;
                }
                let mods = event.modifiers();
                let key = event.key().to_string();
                // Allow Ctrl/Cmd+Shift+L on both connected and exited shells to quote selection.
                if (mods.ctrl() != mods.meta())
                    && mods.shift()
                    && !mods.alt()
                    && key.eq_ignore_ascii_case("l")
                {
                    if let Some(raw) = screen_selection(terminal_id)
                        && let Some(snippet) =
                            format_terminal_selection(tab_number, pane_number, total_panes, &raw)
                    {
                        event.prevent_default();
                        event.stop_propagation();
                        oncontext.call(snippet);
                        focus_composer();
                    }
                    return;
                }
                if !is_connected
                    || mods.meta()
                    || (mods.ctrl() && mods.shift())
                    || (key == "Tab" && mods.shift())
                {
                    return;
                }
                if let Some(bytes) = crate::keys::encode(&key, mods.ctrl(), mods.alt()) {
                    event.prevent_default();
                    onbytes.call(bytes);
                }
            },
            onpaste: move |event| {
                if !is_connected || composing() {
                    return;
                }
                if let Some(native) = event
                    .data()
                    .downcast::<web_sys::Event>()
                    .and_then(|event| event.dyn_ref::<web_sys::ClipboardEvent>())
                    && let Some(data) = native.clipboard_data()
                    && let Ok(text) = data.get_data("text/plain")
                {
                    event.prevent_default();
                    send(text.into_bytes(), onbytes, onerror);
                }
            },
            pre {
                id: "terminal-screen-{terminal_id}",
                class: "terminal-screen",
                tabindex: "0",
                role: "textbox",
                aria_label: "Terminal keyboard input",
                aria_multiline: "true",
                "aria-description": "Tap to type. Shift+Tab returns to terminal controls.",
                onclick: move |_| {
                    // Preserve active text selection rather than collapsing it by focusing the hidden input.
                    if is_connected
                        && screen_selection(terminal_id).is_none()
                        && let Some(field) = field(&focus_id)
                    {
                        let _ = field.focus();
                    }
                },
                span { id: "terminal-measure-{terminal_id}", class: "terminal-cell-measure", aria_hidden: "true", "MMMMMMMMMM" }
                for (index, row) in rows.into_iter().enumerate() {
                    div { key: "row-{index}",
                        for (column, span) in row.into_iter().enumerate() {
                            span { key: "span-{column}", style: span.style, "{span.text}" }
                        }
                    }
                }
            }
            textarea {
                id: field_id,
                aria_label: "Terminal mobile keyboard input",
                tabindex: "-1",
                rows: 1,
                style: "position:absolute;bottom:4px;left:4px;width:1px;height:1px;min-height:1px;max-height:1px;padding:0;border:0;opacity:0.01;resize:none;font-size:16px",
                autocomplete: "off",
                autocapitalize: "off",
                spellcheck: false,
                "autocorrect": "off",
                disabled: !is_connected,
                onmounted: move |_| {
                    if let Some(field) = field(&format!("terminal-input-{terminal_id}")) {
                        reset(&field);
                    }
                },
                oncompositionstart: move |_| composing.set(true),
                oncompositionend: move |_| {
                    composing.set(false);
                    if is_connected {
                        commit(&composition_id, onbytes, onerror);
                    }
                },
                oninput: move |_| {
                    if is_connected && !composing() {
                        commit(&input_id, onbytes, onerror);
                    }
                },
            }
        }
    }
}

fn field(id: &str) -> Option<web_sys::HtmlTextAreaElement> {
    web_sys::window()?
        .document()?
        .get_element_by_id(id)?
        .dyn_into()
        .ok()
}

fn reset(field: &web_sys::HtmlTextAreaElement) {
    field.set_value(crate::input::SENTINEL);
    let _ = field.set_selection_range(1, 1);
}

fn commit(id: &str, onbytes: EventHandler<Vec<u8>>, onerror: EventHandler<String>) {
    if let Some(field) = field(id) {
        let bytes = crate::input::committed(&field.value());
        reset(&field);
        if let Some(bytes) = bytes {
            send(bytes, onbytes, onerror);
        }
    }
}

fn send(bytes: Vec<u8>, onbytes: EventHandler<Vec<u8>>, onerror: EventHandler<String>) {
    if bytes.len() <= 4096 {
        if !bytes.is_empty() {
            onbytes.call(bytes);
        }
    } else {
        onerror.call("Terminal input is limited to 4 KiB per edit or paste.".into());
    }
}
