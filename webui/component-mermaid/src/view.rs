//! Interactive Mermaid diagram viewer with Diagram/Source toggle, zoom/pan, expand, copy, and SVG download.

use std::sync::atomic::{AtomicU64, Ordering};

use dioxus::prelude::*;

use crate::fallback::FallbackCard;
use crate::svg::render_svg_with_prefix;
use crate::svg_util::{copy_text, download_svg_file};

const MIN_ZOOM: f64 = 0.5;
const MAX_ZOOM: f64 = 3.0;
const ZOOM_STEP: f64 = 0.25;

static NEXT_DIAGRAM_ID: AtomicU64 = AtomicU64::new(1);

fn next_diagram_id() -> u64 {
    NEXT_DIAGRAM_ID.fetch_add(1, Ordering::Relaxed)
}

/// Renders a Mermaid code block as an interactive offline SVG with toolbar controls.
#[component]
pub fn MermaidBlock(source: ReadSignal<String>) -> Element {
    let instance_id = use_signal(next_diagram_id);
    let mut show_source = use_signal(|| false);
    let mut zoom = use_signal(|| 1.0_f64);
    let mut pan_x = use_signal(|| 0.0_f64);
    let mut pan_y = use_signal(|| 0.0_f64);
    let mut drag_origin = use_signal(|| None::<(f64, f64, f64, f64)>);
    let mut expanded = use_signal(|| false);
    let mut copied = use_signal(|| false);

    // Track `source` reactively so live token streaming and file edits re-render cleanly.
    let rendered = use_memo(move || {
        let prefix = format!("m{}", instance_id());
        render_svg_with_prefix(&source.read(), &prefix)
    });
    let svg_result = rendered.read().clone();
    let source_text = source.read().clone();

    let Ok(svg) = svg_result else {
        let reason = svg_result
            .err()
            .map_or_else(|| "Unsupported diagram.".into(), |err| err.to_string());
        return rsx! { FallbackCard { reason, source: source_text } };
    };

    let zoom_pct = (zoom() * 100.0).round();
    let transform_style = format!(
        "transform: translate({:.1}px, {:.1}px) scale({:.2}); transform-origin: top left;",
        pan_x(),
        pan_y(),
        zoom()
    );
    let copy_src = source_text.clone();
    let download_svg = svg.clone();
    let expanded_svg = if expanded() {
        let modal_prefix = format!("m{}x", instance_id());
        render_svg_with_prefix(&source_text, &modal_prefix).unwrap_or_else(|_| svg.clone())
    } else {
        String::new()
    };

    rsx! {
        div { class: "mermaid-block",
            div { class: "mermaid-toolbar",
                span { class: "mermaid-badge", "Mermaid" }
                div { class: "mermaid-mode-tabs", role: "tablist", aria_label: "Mermaid view mode",
                    button {
                        r#type: "button",
                        role: "tab",
                        aria_selected: !show_source(),
                        class: if show_source() { "" } else { "active" },
                        onclick: move |_| show_source.set(false),
                        "Diagram"
                    }
                    button {
                        r#type: "button",
                        role: "tab",
                        aria_selected: show_source(),
                        class: if show_source() { "active" } else { "" },
                        onclick: move |_| show_source.set(true),
                        "Source"
                    }
                }
                div { class: "mermaid-controls",
                    if !show_source() {
                        button {
                            r#type: "button",
                            aria_label: "Zoom out",
                            title: "Zoom out",
                            disabled: zoom() <= MIN_ZOOM + 0.01,
                            onclick: move |_| zoom.set((zoom() - ZOOM_STEP).max(MIN_ZOOM)),
                            "-"
                        }
                        button {
                            r#type: "button",
                            class: "mermaid-zoom-reset",
                            title: "Reset zoom and pan",
                            onclick: move |_| {
                                zoom.set(1.0);
                                pan_x.set(0.0);
                                pan_y.set(0.0);
                            },
                            "{zoom_pct:.0}%"
                        }
                        button {
                            r#type: "button",
                            aria_label: "Zoom in",
                            title: "Zoom in",
                            disabled: zoom() >= MAX_ZOOM - 0.01,
                            onclick: move |_| zoom.set((zoom() + ZOOM_STEP).min(MAX_ZOOM)),
                            "+"
                        }
                        button {
                            r#type: "button",
                            title: "Expand diagram",
                            onclick: move |_| expanded.set(true),
                            "Expand"
                        }
                    }
                    button {
                        r#type: "button",
                        onclick: move |_| {
                            copy_text(&copy_src);
                            copied.set(true);
                        },
                        if copied() { "Copied" } else { "Copy" }
                    }
                    button {
                        r#type: "button",
                        onclick: move |_| download_svg_file(&download_svg),
                        "Download .svg"
                    }
                }
            }
            if show_source() {
                pre { class: "mermaid-source",
                    code { "{source_text}" }
                }
            } else {
                div {
                    class: if drag_origin().is_some() { "mermaid-viewport dragging" } else { "mermaid-viewport" },
                    onmousedown: move |evt| {
                        let pt = evt.client_coordinates();
                        drag_origin.set(Some((pt.x, pt.y, pan_x(), pan_y())));
                    },
                    onmousemove: move |evt| {
                        if let Some((ox, oy, sx, sy)) = drag_origin() {
                            let pt = evt.client_coordinates();
                            pan_x.set(sx + (pt.x - ox));
                            pan_y.set(sy + (pt.y - oy));
                        }
                    },
                    onmouseup: move |_| drag_origin.set(None),
                    onmouseleave: move |_| drag_origin.set(None),
                    div {
                        class: "mermaid-canvas",
                        style: "{transform_style}",
                        dangerous_inner_html: "{svg}",
                    }
                }
            }
            if expanded() {
                div {
                    class: "media-lightbox",
                    role: "dialog",
                    aria_modal: "true",
                    aria_label: "Expanded Mermaid diagram",
                    onkeydown: move |evt| {
                        if evt.key() == Key::Escape {
                            expanded.set(false);
                        }
                    },
                    div { class: "media-lightbox-bar",
                        strong { "Mermaid diagram" }
                        div { class: "media-lightbox-actions",
                            button {
                                r#type: "button",
                                onclick: move |_| zoom.set((zoom() - ZOOM_STEP).max(MIN_ZOOM)),
                                "-"
                            }
                            button {
                                r#type: "button",
                                onclick: move |_| {
                                    zoom.set(1.0);
                                    pan_x.set(0.0);
                                    pan_y.set(0.0);
                                },
                                "{zoom_pct:.0}%"
                            }
                            button {
                                r#type: "button",
                                onclick: move |_| zoom.set((zoom() + ZOOM_STEP).min(MAX_ZOOM)),
                                "+"
                            }
                            button {
                                r#type: "button",
                                autofocus: true,
                                onclick: move |_| expanded.set(false),
                                "Close"
                            }
                        }
                    }
                    div { class: "media-lightbox-body",
                        div {
                            class: "mermaid-canvas",
                            style: "{transform_style}",
                            dangerous_inner_html: "{expanded_svg}",
                        }
                    }
                }
            }
        }
    }
}
