//! File editor header toolbar: title, save badges, mode tabs, autosave toggle, and actions.

use dioxus::prelude::*;
use mochiba_webui_component_media::{MediaKind, format_bytes};

use super::autosave::SaveState;
use super::body::{EditorModeTabs, EditorView};

#[component]
#[allow(clippy::too_many_arguments)]
pub(super) fn EditorHeader(
    path: String,
    filename: String,
    media_kind: MediaKind,
    size: u64,
    is_text: bool,
    is_dirty: bool,
    can_edit: bool,
    is_busy: bool,
    has_rich_mode: bool,
    rich_label: &'static str,
    download_url: String,
    mode: Signal<EditorView>,
    save_state: Signal<SaveState>,
    autosave_enabled: Signal<bool>,
    on_toggle_autosave: EventHandler<()>,
    on_save: EventHandler<()>,
    on_reload: EventHandler<()>,
    on_ask: EventHandler<()>,
    on_close: EventHandler<()>,
) -> Element {
    rsx! {
        div { class: "editor-header",
            div { class: "editor-title",
                span { class: "media-kind-badge", "{media_kind.label()}" }
                strong { title: "{path}", "{path}" }
                span { class: "media-meta", "{format_bytes(size)}" }
                if is_dirty { span { class: "editor-dirty-badge", "Unsaved" } }
                if let Some(status) = save_state.read().status_label() {
                    span { class: "editor-save-badge", "{status}" }
                }
            }
            div { class: "editor-actions",
                if is_text {
                    EditorModeTabs { mode, has_rich_mode, rich_label, can_edit }
                }
                if can_edit {
                    button {
                        r#type: "button",
                        class: if autosave_enabled() { "editor-autosave-toggle active" } else { "editor-autosave-toggle" },
                        aria_pressed: autosave_enabled(),
                        title: "Toggle 500 ms debounced autosave",
                        onclick: move |_| on_toggle_autosave.call(()),
                        if autosave_enabled() { "Autosave: On" } else { "Autosave: Off" }
                    }
                    button {
                        class: "primary",
                        disabled: is_busy || !is_dirty,
                        onclick: move |_| on_save.call(()),
                        "Save file"
                    }
                }
                a { class: "button", href: "{download_url}", download: "{filename}", "Download" }
                button { disabled: is_busy, onclick: move |_| on_reload.call(()), "Reload file" }
                button { onclick: move |_| on_ask.call(()), "Ask agent about file" }
                button { disabled: is_busy, onclick: move |_| on_close.call(()), "Close editor" }
            }
        }
    }
}
