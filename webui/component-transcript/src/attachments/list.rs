//! Inline transcript attachment cards for images, SVG, audio, video, and document files.

use dioxus::prelude::*;
use gatehouse_webui_api::attachment_download_url;
use gatehouse_wire::{MessageAttachment, SessionId};
use mochiba_webui_component_media::{
    AudioViewer, ImageViewer, MediaKind, VideoViewer, format_bytes,
};

use super::modal::AttachmentPreviewModal;

#[component]
pub(crate) fn MessageAttachments(
    session: SessionId,
    attachments: Vec<MessageAttachment>,
) -> Element {
    let mut workspaces = use_context::<Signal<mochiba_webui_provider_workbench::Workspaces>>();
    let mut modal = use_signal(|| None::<MessageAttachment>);

    if attachments.is_empty() {
        return rsx! {};
    }

    let mut open_staged = move |path: String| {
        workspaces
            .write()
            .0
            .entry(session)
            .or_default()
            .request_open_file(path, None);
    };

    rsx! {
        div { class: "transcript-attachments",
            for att in attachments {
                {
                    let url = attachment_download_url(session, att.attachment_id, false);
                    let dl_url = attachment_download_url(session, att.attachment_id, true);
                    let media = MediaKind::from_attachment_kind(att.kind);
                    let staged = att.staged_path.clone();
                    let preview_att = att.clone();
                    match media {
                        MediaKind::Image | MediaKind::Svg => rsx! {
                            div { class: "transcript-attachment-item is-media", key: "{att.attachment_id}",
                                ImageViewer {
                                    src: url,
                                    name: att.filename.clone(),
                                    byte_size: Some(att.byte_size),
                                    width: att.width,
                                    height: att.height,
                                    is_thumbnail: true,
                                }
                                div { class: "transcript-attachment-actions",
                                    span { class: "transcript-attachment-name", title: "{att.filename}", "{att.filename}" }
                                    a { class: "button-link", href: "{dl_url}", download: "{att.filename}", "Download" }
                                    if let Some(staged_path) = staged {
                                        button {
                                            r#type: "button",
                                            class: "button-link",
                                            onclick: move |_| open_staged(staged_path.clone()),
                                            "Open in Workspace"
                                        }
                                    }
                                }
                            }
                        },
                        MediaKind::Audio => rsx! {
                            div { class: "transcript-attachment-item is-av", key: "{att.attachment_id}",
                                AudioViewer {
                                    src: url,
                                    name: att.filename.clone(),
                                    byte_size: Some(att.byte_size),
                                }
                                if let Some(staged_path) = staged {
                                    div { class: "transcript-attachment-actions",
                                        button {
                                            r#type: "button",
                                            class: "button-link",
                                            onclick: move |_| open_staged(staged_path.clone()),
                                            "Open in Workspace"
                                        }
                                    }
                                }
                            }
                        },
                        MediaKind::Video => rsx! {
                            div { class: "transcript-attachment-item is-av", key: "{att.attachment_id}",
                                VideoViewer {
                                    src: url,
                                    name: att.filename.clone(),
                                    byte_size: Some(att.byte_size),
                                }
                                if let Some(staged_path) = staged {
                                    div { class: "transcript-attachment-actions",
                                        button {
                                            r#type: "button",
                                            class: "button-link",
                                            onclick: move |_| open_staged(staged_path.clone()),
                                            "Open in Workspace"
                                        }
                                    }
                                }
                            }
                        },
                        _ => rsx! {
                            div { class: "transcript-attachment-card", key: "{att.attachment_id}",
                                span { class: "media-kind-badge", "{media.label()}" }
                                div { class: "transcript-attachment-info",
                                    span { class: "transcript-attachment-name", title: "{att.filename}", "{att.filename}" }
                                    span { class: "transcript-attachment-meta", "{format_bytes(att.byte_size)}" }
                                }
                                div { class: "transcript-attachment-actions",
                                    button {
                                        r#type: "button",
                                        onclick: move |_| modal.set(Some(preview_att.clone())),
                                        "Preview"
                                    }
                                    a {
                                        class: "button",
                                        href: "{dl_url}",
                                        download: "{att.filename}",
                                        "Download"
                                    }
                                    if let Some(staged_path) = staged {
                                        button {
                                            r#type: "button",
                                            onclick: move |_| open_staged(staged_path.clone()),
                                            "Open in Workspace"
                                        }
                                    }
                                }
                            }
                        },
                    }
                }
            }
        }
        if let Some(att) = modal() {
            AttachmentPreviewModal {
                session,
                attachment: att,
                onclose: move |()| modal.set(None),
            }
        }
    }
}
