//! DOM file intake, drag-drop, clipboard files, and >32 KiB paste auto-conversion.

use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_webui_model::{DraftAttachment, push_draft_attachment};
use gatehouse_wire::{
    MAX_ATTACHMENT_FILE_BYTES, MAX_ATTACHMENT_IMAGE_BYTES, MAX_INLINE_TEXT_PASTE_BYTES,
    MAX_MESSAGE_ATTACHMENTS, RequestId, SessionId, is_valid_attachment_filename,
};
use mochiba_webui_component_media::{MediaKind, classify_media};

use crate::handles::AttachmentHandles;
use crate::upload::pump_uploads;

/// Reads selected `web_sys::File` handles directly from a DOM `<input type="file">`.
pub fn add_input_files(
    input: &web_sys::HtmlInputElement,
    client: &Client,
    session: Option<SessionId>,
    items: Signal<Vec<DraftAttachment>>,
    handles: &AttachmentHandles,
    error: Signal<String>,
) {
    if let Some(files) = input.files() {
        add_browser_files(&files, client, session, items, handles, error);
    }
    input.set_value("");
}

/// Converts a browser `FileList` (capped at `MAX_MESSAGE_ATTACHMENTS + 1`) into draft attachments.
pub fn add_browser_files(
    files: &web_sys::FileList,
    client: &Client,
    session: Option<SessionId>,
    items: Signal<Vec<DraftAttachment>>,
    handles: &AttachmentHandles,
    error: Signal<String>,
) {
    let cap = u32::try_from(MAX_MESSAGE_ATTACHMENTS + 1).unwrap_or(101);
    let selected: Vec<web_sys::File> = (0..files.length().min(cap))
        .filter_map(|i| files.get(i))
        .collect();
    add_browser_selection(selected, client, session, items, handles, error);
}

/// Extracts pasted files synchronously before the clipboard event returns.
pub fn clipboard_files(data: &web_sys::DataTransfer) -> Vec<web_sys::File> {
    let items = data.items();
    (0..items.length())
        .filter_map(|i| items.get(i))
        .filter(|i| i.kind() == "file")
        .filter_map(|i| i.get_as_file().ok().flatten())
        .take(MAX_MESSAGE_ATTACHMENTS + 1)
        .collect()
}

/// Validates DOM `File` handles without copying bytes into WASM memory and starts uploads immediately.
pub fn add_browser_selection(
    files: Vec<web_sys::File>,
    client: &Client,
    session: Option<SessionId>,
    mut items: Signal<Vec<DraftAttachment>>,
    handles: &AttachmentHandles,
    mut error: Signal<String>,
) {
    if files.is_empty() {
        return;
    }
    error.set(String::new());
    let mut added = false;

    for file in files {
        if items.read().len() >= MAX_MESSAGE_ATTACHMENTS {
            error.set(format!(
                "Attach up to {MAX_MESSAGE_ATTACHMENTS} files per message."
            ));
            break;
        }
        let name = file.name();
        if !is_valid_attachment_filename(&name) {
            error.set(format!("Invalid attachment filename `{name}`."));
            continue;
        }
        let mime = {
            let raw = file.type_();
            if raw.is_empty() {
                "application/octet-stream".to_owned()
            } else {
                raw
            }
        };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let byte_size = file.size().max(0.0) as u64;
        let media = classify_media(Some(&mime), &name);
        let kind = media.to_attachment_kind();
        let limit = kind.max_bytes();
        if byte_size == 0 {
            error.set(format!("`{name}` is empty and cannot be attached."));
            continue;
        }
        if byte_size > limit {
            let limit_label = if limit == MAX_ATTACHMENT_IMAGE_BYTES {
                "10 MiB"
            } else {
                "50 MiB"
            };
            error.set(format!("`{name}` exceeds the {limit_label} upload limit."));
            continue;
        }

        let id = RequestId::new();
        let Ok(draft) = DraftAttachment::queued(id, name, mime, kind, byte_size) else {
            error.set("This file exceeds attachment limits.".into());
            continue;
        };
        let blob: web_sys::Blob = file.into();
        handles.insert(id, blob, media.is_image_like());
        if push_draft_attachment(&mut items.write(), draft).is_ok() {
            added = true;
        } else {
            handles.remove(id);
        }
    }

    if added && let Some(session_id) = session {
        pump_uploads(client, session_id, items, handles);
    }
}

/// Auto-converts plain-text pastes over 32 KiB (up to 50 MiB) into named `Blob` attachments.
pub fn add_large_paste(
    data: &web_sys::DataTransfer,
    client: &Client,
    session: Option<SessionId>,
    mut items: Signal<Vec<DraftAttachment>>,
    handles: &AttachmentHandles,
    mut error: Signal<String>,
) -> bool {
    let Ok(text) = data.get_data("text/plain") else {
        return false;
    };
    let byte_size = text.len() as u64;
    if byte_size <= MAX_INLINE_TEXT_PASTE_BYTES as u64 {
        return false;
    }
    if byte_size > MAX_ATTACHMENT_FILE_BYTES {
        error.set("Pasted content exceeds the 50 MiB attachment limit.".into());
        return true;
    }
    if items.read().len() >= MAX_MESSAGE_ATTACHMENTS {
        error.set(format!(
            "Attach up to {MAX_MESSAGE_ATTACHMENTS} files per message."
        ));
        return true;
    }

    let (ext, mime, media) = sniff_paste_kind(&text);
    let existing = items.read();
    let filename = next_paste_name(&existing, ext);
    drop(existing);

    let parts = js_sys::Array::new();
    parts.push(&wasm_bindgen::JsValue::from_str(&text));
    let bag = web_sys::BlobPropertyBag::new();
    bag.set_type(mime);
    let Ok(blob) = web_sys::Blob::new_with_str_sequence_and_options(&parts, &bag) else {
        error.set("Could not package pasted text as an attachment.".into());
        return true;
    };

    let id = RequestId::new();
    let Ok(draft) = DraftAttachment::queued(
        id,
        filename,
        mime.to_owned(),
        media.to_attachment_kind(),
        byte_size,
    ) else {
        return false;
    };
    handles.insert(id, blob, false);
    if push_draft_attachment(&mut items.write(), draft).is_err() {
        handles.remove(id);
        return false;
    }
    error.set(String::new());
    if let Some(session_id) = session {
        pump_uploads(client, session_id, items, handles);
    }
    true
}

fn sniff_paste_kind(text: &str) -> (&'static str, &'static str, MediaKind) {
    let trimmed = text.trim();
    if ((trimmed.starts_with('{') && trimmed.ends_with('}'))
        || (trimmed.starts_with('[') && trimmed.ends_with(']')))
        && trimmed.len() <= 512 * 1024
        && trimmed.contains(':')
    {
        return ("json", "application/json", MediaKind::Json);
    }
    if trimmed.starts_with("# ") || trimmed.contains("\n```") || trimmed.starts_with("## ") {
        return ("md", "text/markdown", MediaKind::Markdown);
    }
    ("txt", "text/plain", MediaKind::Text)
}

fn next_paste_name(existing: &[DraftAttachment], ext: &str) -> String {
    for n in 1..=999_u32 {
        let candidate = format!("pasted-{n}.{ext}");
        if !existing.iter().any(|item| item.name == candidate) {
            return candidate;
        }
    }
    format!("pasted.{ext}")
}
