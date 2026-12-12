//! Inline PDF document viewer backed by verified `%PDF-` same-origin endpoints.

use dioxus::prelude::*;

use crate::classify::{format_bytes, with_download_param};

/// Renders an authenticated same-origin PDF inside an inline iframe with open/download actions.
#[component]
pub fn PdfViewer(src: String, name: String, #[props(default)] byte_size: Option<u64>) -> Element {
    let download_url = with_download_param(&src);
    rsx! {
        div { class: "media-pdf-viewer",
            div { class: "media-toolbar",
                div { class: "media-toolbar-info",
                    span { class: "media-kind-badge", "PDF" }
                    span { class: "media-filename", title: "{name}", "{name}" }
                    if let Some(size) = byte_size {
                        span { class: "media-meta", "{format_bytes(size)}" }
                    }
                }
                div { class: "media-toolbar-actions",
                    a {
                        class: "button",
                        href: "{src}",
                        target: "_blank",
                        rel: "noopener noreferrer",
                        "Open in new tab"
                    }
                    a {
                        class: "button",
                        href: "{download_url}",
                        download: "{name}",
                        "Download PDF"
                    }
                }
            }
            iframe {
                class: "pdf-frame",
                src: "{src}",
                title: "{name}",
            }
        }
    }
}
