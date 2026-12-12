//! Audio and video players backed by HTTP Range-capable same-origin endpoints.

use dioxus::prelude::*;

use crate::classify::{format_bytes, with_download_param};

/// Renders an inline audio player with metadata preloading and a download link.
#[component]
pub fn AudioViewer(src: String, name: String, #[props(default)] byte_size: Option<u64>) -> Element {
    let download_url = with_download_param(&src);
    rsx! {
        div { class: "media-av-card media-audio-viewer",
            div { class: "media-toolbar",
                div { class: "media-toolbar-info",
                    span { class: "media-kind-badge", "AUDIO" }
                    span { class: "media-filename", title: "{name}", "{name}" }
                    if let Some(size) = byte_size {
                        span { class: "media-meta", "{format_bytes(size)}" }
                    }
                }
                div { class: "media-toolbar-actions",
                    a {
                        class: "button",
                        href: "{download_url}",
                        download: "{name}",
                        "Download"
                    }
                }
            }
            audio {
                class: "media-audio-el",
                controls: true,
                preload: "metadata",
                src: "{src}",
            }
        }
    }
}

/// Renders an inline video player with Range seek support and a download link.
#[component]
pub fn VideoViewer(src: String, name: String, #[props(default)] byte_size: Option<u64>) -> Element {
    let download_url = with_download_param(&src);
    rsx! {
        div { class: "media-av-card media-video-viewer",
            div { class: "media-toolbar",
                div { class: "media-toolbar-info",
                    span { class: "media-kind-badge", "VIDEO" }
                    span { class: "media-filename", title: "{name}", "{name}" }
                    if let Some(size) = byte_size {
                        span { class: "media-meta", "{format_bytes(size)}" }
                    }
                }
                div { class: "media-toolbar-actions",
                    a {
                        class: "button",
                        href: "{download_url}",
                        download: "{name}",
                        "Download"
                    }
                }
            }
            video {
                class: "media-video-el",
                controls: true,
                preload: "metadata",
                playsinline: true,
                src: "{src}",
            }
        }
    }
}
