use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{RequestId, SessionId};
use mochiba_webui_provider_workbench::{PreviewViewport, Workspaces};

use super::controls::PreviewControls;
use super::validation::{
    build_preview_request, format_preview_error, is_safe_preview_url, preview_frame_key,
    resolve_active_preview,
};

#[component]
pub(crate) fn BrowserPreview(
    client: Client,
    session: SessionId,
    mut state: Signal<Workspaces>,
) -> Element {
    let mut refresh_tick = use_signal(|| 0_u32);
    let mut reload_nonce = use_signal(|| 0_u32);
    let mut is_submitting = use_signal(|| false);
    let mut action_error = use_signal(|| Option::<String>::None);

    let list_client = client.clone();
    let previews = use_resource(move || {
        let client = list_client.clone();
        let _ = refresh_tick();
        async move { client.list_previews(session).await }
    });

    let workspace = state.read().0.get(&session).cloned().unwrap_or_default();
    let create_client = client.clone();
    let delete_client = client;

    let launch_preview = move |(port_input, path_input): (String, String)| {
        if is_submitting() {
            return;
        }
        let request = match build_preview_request(&port_input, &path_input) {
            Ok(req) => req,
            Err(message) => {
                action_error.set(Some(message));
                return;
            }
        };
        action_error.set(None);
        is_submitting.set(true);
        {
            let mut guard = state.write();
            let ws = guard.0.entry(session).or_default();
            ws.preview_port = request.port.to_string();
            request.normalized_path().clone_into(&mut ws.preview_path);
        }
        let api = create_client.clone();
        spawn(async move {
            match api.create_preview(session, &request).await {
                Ok(tunnel) => {
                    {
                        let mut guard = state.write();
                        let ws = guard.0.entry(session).or_default();
                        ws.active_preview_id = Some(tunnel.preview_id);
                        ws.preview_port = tunnel.port.to_string();
                        ws.preview_path = tunnel.path;
                    }
                    reload_nonce += 1;
                    refresh_tick += 1;
                }
                Err(error) => {
                    action_error.set(Some(format_preview_error(request.port, error)));
                }
            }
            is_submitting.set(false);
        });
    };

    let stop_preview = move |preview_id: RequestId| {
        if is_submitting() {
            return;
        }
        action_error.set(None);
        is_submitting.set(true);
        let api = delete_client.clone();
        spawn(async move {
            match api.delete_preview(session, preview_id).await {
                Ok(()) => {
                    if let Some(ws) = state.write().0.get_mut(&session)
                        && ws.active_preview_id == Some(preview_id)
                    {
                        ws.active_preview_id = None;
                    }
                    refresh_tick += 1;
                }
                Err(error) => action_error.set(Some(error.to_string())),
            }
            is_submitting.set(false);
        });
    };

    rsx! {
        style { {include_str!("preview.css")} }
        section { class: "browser-preview", aria_label: "Browser preview",
            match previews.read().as_ref() {
                None => rsx! {
                    div { class: "preview-status", role: "status", "Loading browser preview..." }
                },
                Some(Err(error)) => rsx! {
                    div { class: "preview-error", role: "alert",
                        p { "Could not load browser preview. {error}" }
                        button {
                            r#type: "button",
                            onclick: move |_| { refresh_tick += 1; },
                            "Retry"
                        }
                    }
                },
                Some(Ok(list)) if !list.available => {
                    let reason = list
                        .unavailable_reason
                        .as_deref()
                        .unwrap_or("Browser preview is unavailable for this session.");
                    rsx! {
                        div { class: "preview-unavailable", role: "status",
                            p { "{reason}" }
                            button {
                                r#type: "button",
                                onclick: move |_| { refresh_tick += 1; },
                                "Retry"
                            }
                        }
                    }
                }
                Some(Ok(list)) => {
                    let active = resolve_active_preview(&list.items, workspace.active_preview_id)
                        .cloned();
                    let items = list.items.clone();
                    let select_items = items.clone();
                    rsx! {
                        PreviewControls {
                            port_input: workspace.preview_port.clone(),
                            path_input: workspace.preview_path.clone(),
                            viewport: workspace.preview_viewport,
                            previews: items,
                            active: active.clone(),
                            is_submitting: is_submitting(),
                            on_port_change: move |value: String| {
                                state.write().0.entry(session).or_default().preview_port = value;
                            },
                            on_path_change: move |value: String| {
                                state.write().0.entry(session).or_default().preview_path = value;
                            },
                            on_launch: launch_preview,
                            on_select_preview: move |id: RequestId| {
                                let mut guard = state.write();
                                let ws = guard.0.entry(session).or_default();
                                ws.active_preview_id = Some(id);
                                if let Some(chosen) = select_items.iter().find(|item| item.preview_id == id) {
                                    ws.preview_port = chosen.port.to_string();
                                    ws.preview_path.clone_from(&chosen.path);
                                }
                            },
                            on_viewport_change: move |preset: PreviewViewport| {
                                state.write().0.entry(session).or_default().preview_viewport = preset;
                            },
                            on_reload: move |()| {
                                reload_nonce += 1;
                            },
                            on_stop: stop_preview,
                        }
                        if let Some(error) = action_error() {
                            p { class: "preview-inline-error error", role: "alert", "{error}" }
                        }
                        if let Some(current) = active {
                            if is_safe_preview_url(&current.url) {
                                div { class: "preview-stage",
                                    div { class: "preview-frame-wrap {workspace.preview_viewport.css_class()}",
                                        // Single-item keyed loop routes through Dioxus keyed diffing so reload remounts the iframe.
                                        for frame_key in [preview_frame_key(current.preview_id, reload_nonce())] {
                                            iframe {
                                                key: "{frame_key}",
                                                class: "preview-iframe",
                                                title: "Session preview on port {current.port}",
                                                src: "{current.url}",
                                                referrerpolicy: "no-referrer",
                                                "sandbox": "allow-scripts allow-same-origin allow-forms allow-popups allow-modals allow-downloads",
                                            }
                                        }
                                    }
                                }
                            } else {
                                p { class: "preview-inline-error error", role: "alert", "Blocked unsafe preview URL." }
                            }
                        } else {
                            div { class: "preview-empty",
                                p { "Start a dev server in this session and pick a port above to preview it here." }
                            }
                        }
                    }
                }
            }
        }
    }
}
