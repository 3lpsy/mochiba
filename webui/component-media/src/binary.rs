//! Metadata card and download action for archive, binary, or oversized files.

use dioxus::prelude::*;

use crate::classify::{MediaKind, format_bytes, with_download_param};

/// Renders a dark-mode metadata card for binary or archive files with download action.
#[component]
pub fn BinaryFileCard(
    name: String,
    media_type: String,
    byte_size: u64,
    download_url: String,
    #[props(default)] sha256: Option<String>,
    #[props(default)] kind: MediaKind,
) -> Element {
    let url = with_download_param(&download_url);
    let digest_prefix = sha256
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(12).collect::<String>());

    rsx! {
        div { class: "media-binary-card",
            div { class: "media-binary-icon", "{kind.label()}" }
            div { class: "media-binary-meta",
                strong { class: "media-filename", title: "{name}", "{name}" }
                div { class: "media-binary-details",
                    span { "{media_type}" }
                    span { "{format_bytes(byte_size)}" }
                    if let Some(prefix) = digest_prefix {
                        span { class: "media-digest", "sha256:{prefix}" }
                    }
                }
            }
            a {
                class: "button primary",
                href: "{url}",
                download: "{name}",
                "Download"
            }
        }
    }
}
