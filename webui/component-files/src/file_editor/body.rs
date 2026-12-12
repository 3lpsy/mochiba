//! Workspace file content body (media viewers, rich previews, syntax-highlighted source, editor).

use dioxus::prelude::*;
use mochiba_webui_component_media::{
    AudioViewer, BinaryFileCard, CsvViewer, HtmlViewer, ImageViewer, JsonViewer, MediaKind,
    PdfViewer, VideoViewer,
};
use mochiba_webui_component_ui::{CodeView, Markdown};
use mochiba_webui_provider_workbench::OpenFile;

use super::code_editor::CodeEditor;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EditorView {
    Rich,
    Source,
    Edit,
}

#[component]
pub(super) fn EditorModeTabs(
    mode: Signal<EditorView>,
    has_rich_mode: bool,
    rich_label: &'static str,
    can_edit: bool,
) -> Element {
    let mut mode = mode;
    rsx! {
        div { class: "media-mode-tabs", role: "tablist", aria_label: "File view mode",
            if has_rich_mode {
                button {
                    r#type: "button",
                    role: "tab",
                    aria_selected: mode() == EditorView::Rich,
                    class: if mode() == EditorView::Rich { "active" } else { "" },
                    onclick: move |_| mode.set(EditorView::Rich),
                    "{rich_label}"
                }
            }
            button {
                r#type: "button",
                role: "tab",
                aria_selected: mode() == EditorView::Source,
                class: if mode() == EditorView::Source { "active" } else { "" },
                onclick: move |_| mode.set(EditorView::Source),
                if has_rich_mode { "Source" } else { "Highlighted" }
            }
            if can_edit {
                button {
                    r#type: "button",
                    role: "tab",
                    aria_selected: mode() == EditorView::Edit,
                    class: if mode() == EditorView::Edit { "active" } else { "" },
                    onclick: move |_| mode.set(EditorView::Edit),
                    "Edit"
                }
            }
        }
    }
}

#[component]
pub(super) fn EditorBody(
    file: OpenFile,
    filename: String,
    lang: Option<String>,
    input_id: String,
    source_id: String,
    mode: EditorView,
    has_rich_mode: bool,
    can_edit: bool,
    target_line: Option<u32>,
    draft: Signal<String>,
    onedit: EventHandler<()>,
    oncommentline: EventHandler<u32>,
) -> Element {
    if !file.is_text {
        return rsx! {
            div { class: "workspace-media-body",
                match file.media_kind {
                    MediaKind::Image | MediaKind::Svg => rsx! {
                        ImageViewer {
                            src: file.content_url.clone(),
                            name: filename,
                            byte_size: Some(file.size),
                        }
                    },
                    MediaKind::Pdf => rsx! {
                        PdfViewer {
                            src: file.content_url.clone(),
                            name: filename,
                            byte_size: Some(file.size),
                        }
                    },
                    MediaKind::Audio => rsx! {
                        AudioViewer {
                            src: file.content_url.clone(),
                            name: filename,
                            byte_size: Some(file.size),
                        }
                    },
                    MediaKind::Video => rsx! {
                        VideoViewer {
                            src: file.content_url.clone(),
                            name: filename,
                            byte_size: Some(file.size),
                        }
                    },
                    other => rsx! {
                        BinaryFileCard {
                            name: filename,
                            media_type: "application/octet-stream".to_owned(),
                            byte_size: file.size,
                            download_url: file.content_url.clone(),
                            kind: other,
                        }
                    },
                }
            }
        };
    }

    if mode == EditorView::Edit && can_edit {
        return rsx! {
            CodeEditor {
                input_id,
                lang,
                target_line,
                draft,
                onedit,
                oncommentline,
            }
        };
    }

    if mode == EditorView::Rich && has_rich_mode {
        return rsx! {
            div { class: "workspace-rich-body",
                match file.media_kind {
                    MediaKind::Markdown => rsx! { Markdown { text: draft() } },
                    MediaKind::Html => rsx! {
                        HtmlViewer {
                            html: draft(),
                            name: filename,
                            download_url: Some(file.content_url.clone()),
                            hide_toolbar_tabs: true,
                        }
                    },
                    MediaKind::Json => rsx! {
                        JsonViewer { text: draft(), name: filename, hide_mode_tabs: true }
                    },
                    MediaKind::Csv => rsx! {
                        CsvViewer { text: draft(), name: filename, hide_mode_tabs: true }
                    },
                    _ => rsx! {
                        CodeView {
                            text: draft(),
                            language: lang,
                            view_id: Some(source_id),
                            target_line,
                            oncommentline: Some(oncommentline),
                        }
                    },
                }
            }
        };
    }

    rsx! {
        CodeView {
            text: draft(),
            language: lang,
            view_id: Some(source_id),
            target_line,
            oncommentline: Some(oncommentline),
        }
    }
}

pub(super) fn selection_context(path: &str, text: &str, id: &str) -> String {
    use wasm_bindgen::JsCast;
    let selection = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.get_element_by_id(id))
        .and_then(|e| e.dyn_into::<web_sys::HtmlTextAreaElement>().ok())
        .and_then(|e| Some((e.selection_start().ok()??, e.selection_end().ok()??)));
    if let Some((start, end)) = selection.filter(|(start, end)| end > start) {
        let before =
            String::from_utf16_lossy(&text.encode_utf16().take(start as usize).collect::<Vec<_>>());
        let selected = String::from_utf16_lossy(
            &text
                .encode_utf16()
                .skip(start as usize)
                .take((end - start).min(16384) as usize)
                .collect::<Vec<_>>(),
        );
        let first =
            before.lines().count() + usize::from(before.is_empty() || before.ends_with('\n'));
        return format!("Please review `{path}` starting at line {first}:\n```\n{selected}\n```");
    }
    format!("Please review `{path}`.")
}

#[component]
pub(super) fn DiscardConfirm(on_discard: EventHandler<()>, on_keep: EventHandler<()>) -> Element {
    rsx! {
        div { class: "discard-confirm", role: "alert",
            p { "Discard unsaved changes?" }
            button { onclick: move |_| on_discard.call(()), "Discard changes" }
            button { onclick: move |_| on_keep.call(()), "Keep editing" }
        }
    }
}

#[component]
pub(super) fn ReloadConfirm(
    is_busy: bool,
    on_reload: EventHandler<()>,
    on_keep: EventHandler<()>,
) -> Element {
    rsx! {
        div { class: "discard-confirm",
            p { "Reload from the runtime? Unsaved edits in this file will be discarded." }
            button { disabled: is_busy, onclick: move |_| on_reload.call(()), "Confirm reload" }
            button { onclick: move |_| on_keep.call(()), "Keep draft" }
        }
    }
}
