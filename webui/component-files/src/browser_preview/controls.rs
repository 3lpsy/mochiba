use dioxus::prelude::*;
use gatehouse_webui_api::PreviewTunnel;
use gatehouse_wire::RequestId;
use mochiba_webui_provider_workbench::PreviewViewport;

use super::validation::{QUICK_PORTS, is_safe_preview_url};

#[component]
pub(super) fn PreviewControls(
    port_input: String,
    path_input: String,
    viewport: PreviewViewport,
    previews: Vec<PreviewTunnel>,
    active: Option<PreviewTunnel>,
    is_submitting: bool,
    on_port_change: EventHandler<String>,
    on_path_change: EventHandler<String>,
    on_launch: EventHandler<(String, String)>,
    on_select_preview: EventHandler<RequestId>,
    on_viewport_change: EventHandler<PreviewViewport>,
    on_reload: EventHandler<()>,
    on_stop: EventHandler<RequestId>,
) -> Element {
    let active_port = active.as_ref().map(|item| item.port);
    let submit_port = port_input.clone();
    let submit_path = path_input.clone();

    rsx! {
        div { class: "preview-toolbar",
            div { class: "preview-bar",
                div { class: "preview-presets", role: "group", aria_label: "Quick preview ports",
                    for port in QUICK_PORTS {
                        button {
                            key: "{port}",
                            r#type: "button",
                            class: if active_port == Some(port) {
                                "preview-port-preset active"
                            } else {
                                "preview-port-preset"
                            },
                            aria_pressed: active_port == Some(port),
                            disabled: is_submitting,
                            onclick: {
                                let path = path_input.clone();
                                move |_| {
                                    let port_text = port.to_string();
                                    on_port_change.call(port_text.clone());
                                    on_launch.call((port_text, path.clone()));
                                }
                            },
                            "{port}"
                        }
                    }
                }
                form {
                    class: "preview-form",
                    onsubmit: move |event| {
                        event.prevent_default();
                        if !is_submitting {
                            on_launch.call((submit_port.clone(), submit_path.clone()));
                        }
                    },
                    input {
                        class: "preview-port-input",
                        r#type: "number",
                        min: "1024",
                        max: "65535",
                        aria_label: "Preview port",
                        placeholder: "3000",
                        value: "{port_input}",
                        disabled: is_submitting,
                        oninput: move |event| on_port_change.call(event.value()),
                    }
                    input {
                        class: "preview-path-input",
                        r#type: "text",
                        aria_label: "Preview path",
                        placeholder: "/",
                        value: "{path_input}",
                        disabled: is_submitting,
                        oninput: move |event| on_path_change.call(event.value()),
                    }
                    button {
                        class: "primary preview-go",
                        r#type: "submit",
                        disabled: is_submitting,
                        if active.is_some() { "Go" } else { "Preview" }
                    }
                }
            }
            if let Some(current) = active {
                div { class: "preview-actions",
                    if previews.len() > 1 {
                        select {
                            class: "preview-selector",
                            aria_label: "Active preview port",
                            value: "{current.preview_id}",
                            disabled: is_submitting,
                            onchange: move |event| {
                                if let Ok(id) = event.value().parse::<RequestId>() {
                                    on_select_preview.call(id);
                                }
                            },
                            for item in &previews {
                                option {
                                    key: "{item.preview_id}",
                                    value: "{item.preview_id}",
                                    selected: item.preview_id == current.preview_id,
                                    ":{item.port}{item.path}"
                                }
                            }
                        }
                    } else {
                        span { class: "preview-target", ":{current.port}{current.path}" }
                    }
                    div { class: "preview-viewports", role: "group", aria_label: "Preview viewport",
                        for preset in PreviewViewport::ALL {
                            button {
                                key: "{preset.css_class()}",
                                r#type: "button",
                                class: if viewport == preset {
                                    "preview-viewport-btn active"
                                } else {
                                    "preview-viewport-btn"
                                },
                                aria_label: preset.label(),
                                aria_pressed: viewport == preset,
                                onclick: move |_| on_viewport_change.call(preset),
                                "{preset.label()}"
                            }
                        }
                    }
                    div { class: "preview-utility",
                        button {
                            r#type: "button",
                            disabled: is_submitting,
                            onclick: move |_| on_reload.call(()),
                            "Reload"
                        }
                        if is_safe_preview_url(&current.url) {
                            a {
                                class: "button",
                                href: "{current.url}",
                                target: "_blank",
                                rel: "noopener noreferrer",
                                "Open in tab"
                            }
                        }
                        button {
                            r#type: "button",
                            class: "danger",
                            disabled: is_submitting,
                            onclick: move |_| on_stop.call(current.preview_id),
                            "Stop preview"
                        }
                    }
                }
            }
        }
    }
}
