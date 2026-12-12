//! Safe raster and SVG image viewer with fullscreen lightbox (`Fit`, `1x`, `2x`).

use dioxus::prelude::*;

use crate::classify::{format_bytes, with_download_param};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LightboxZoom {
    Fit,
    OneX,
    TwoX,
}

/// Renders PNG, JPEG, WebP, GIF, and SVG exclusively via `<img src>` with a fullscreen lightbox.
#[component]
pub fn ImageViewer(
    src: String,
    name: String,
    #[props(default)] byte_size: Option<u64>,
    #[props(default)] width: Option<u32>,
    #[props(default)] height: Option<u32>,
    #[props(default)] is_thumbnail: bool,
) -> Element {
    let mut open = use_signal(|| false);
    let mut zoom = use_signal(|| LightboxZoom::Fit);
    let download_url = with_download_param(&src);
    let meta = build_meta(byte_size, width, height);

    rsx! {
        div { class: if is_thumbnail { "media-image-thumb" } else { "media-image-viewer" },
            if !is_thumbnail {
                div { class: "media-toolbar",
                    div { class: "media-toolbar-info",
                        span { class: "media-filename", title: "{name}", "{name}" }
                        if !meta.is_empty() {
                            span { class: "media-meta", "{meta}" }
                        }
                    }
                    div { class: "media-toolbar-actions",
                        button {
                            r#type: "button",
                            onclick: move |_| {
                                zoom.set(LightboxZoom::Fit);
                                open.set(true);
                            },
                            "Lightbox"
                        }
                        a {
                            class: "button",
                            href: "{download_url}",
                            download: "{name}",
                            "Download"
                        }
                    }
                }
            }
            button {
                r#type: "button",
                class: "media-image-trigger",
                aria_label: "Inspect {name}",
                onclick: move |_| {
                    zoom.set(LightboxZoom::Fit);
                    open.set(true);
                },
                // SVG and raster images both render strictly via <img src> (zero inline SVG/iframe).
                img {
                    class: "media-image-el",
                    src: "{src}",
                    alt: "{name}",
                    loading: "lazy",
                }
            }
            if open() {
                div {
                    class: "media-lightbox",
                    role: "dialog",
                    aria_modal: "true",
                    aria_label: "Image preview: {name}",
                    onkeydown: move |evt| {
                        if evt.key() == Key::Escape {
                            open.set(false);
                        }
                    },
                    div { class: "media-lightbox-bar",
                        div { class: "media-toolbar-info",
                            strong { "{name}" }
                            if !meta.is_empty() {
                                span { class: "media-meta", "{meta}" }
                            }
                        }
                        div { class: "media-lightbox-actions",
                            button {
                                r#type: "button",
                                class: if zoom() == LightboxZoom::Fit { "active" } else { "" },
                                onclick: move |_| zoom.set(LightboxZoom::Fit),
                                "Fit"
                            }
                            button {
                                r#type: "button",
                                class: if zoom() == LightboxZoom::OneX { "active" } else { "" },
                                onclick: move |_| zoom.set(LightboxZoom::OneX),
                                "1x"
                            }
                            button {
                                r#type: "button",
                                class: if zoom() == LightboxZoom::TwoX { "active" } else { "" },
                                onclick: move |_| zoom.set(LightboxZoom::TwoX),
                                "2x"
                            }
                            a {
                                class: "button",
                                href: "{download_url}",
                                download: "{name}",
                                "Download"
                            }
                            button {
                                r#type: "button",
                                autofocus: true,
                                onclick: move |_| open.set(false),
                                "Close"
                            }
                        }
                    }
                    div { class: "media-lightbox-body",
                        img {
                            class: match zoom() {
                                LightboxZoom::Fit => "media-lightbox-img fit",
                                LightboxZoom::OneX => "media-lightbox-img one-x",
                                LightboxZoom::TwoX => "media-lightbox-img two-x",
                            },
                            src: "{src}",
                            alt: "{name}",
                        }
                    }
                }
            }
        }
    }
}

fn build_meta(byte_size: Option<u64>, width: Option<u32>, height: Option<u32>) -> String {
    let mut parts = Vec::new();
    if let (Some(w), Some(h)) = (width, height) {
        parts.push(format!("{w}x{h}"));
    }
    if let Some(size) = byte_size {
        parts.push(format_bytes(size));
    }
    parts.join(" · ")
}
