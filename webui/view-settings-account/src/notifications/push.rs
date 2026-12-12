//! Browser Web Push settings section rendered alongside account webhook notification rules.

use dioxus::prelude::*;
use gatehouse_webui_api::{ApiError, Client};
use gatehouse_wire::{ActorId, RequestId, WebPushSubscriptionSummary};
use mochiba_webui_provider_workbench::{
    clear_push_device_id, load_push_device_id, save_push_device_id,
};

use super::push_browser::{
    BrowserPushStatus, PermissionState, inspect_browser_push_status, subscribe_browser_push,
    unsubscribe_local_push,
};

#[component]
#[allow(clippy::too_many_lines)]
pub(crate) fn PushNotifications(client: Client, actor: ActorId) -> Element {
    let mut refresh = use_signal(|| 0_u32);
    let mut busy = use_signal(|| false);
    let mut status_msg = use_signal(String::new);
    let mut error_msg = use_signal(String::new);
    let mut local_device_id = use_signal(move || load_push_device_id(actor));

    let api = client.clone();
    let data = use_resource(move || {
        let _ = refresh();
        let api = api.clone();
        async move {
            let config = api.push_config().await?;
            let list = if config.enabled {
                api.push_subscriptions().await?
            } else {
                gatehouse_wire::WebPushSubscriptionListResponse {
                    subscriptions: Vec::new(),
                }
            };
            let browser = inspect_browser_push_status().await;
            Ok::<_, ApiError>((config, list.subscriptions, browser))
        }
    });

    rsx! {
        section { class: "push-notification-settings",
            h3 { "Browser push notifications" }
            p { class: "muted", "Receive approval prompts, input requests, turn completions, and session failures on this device even when Gatehouse is closed." }
            match &*data.read_unchecked() {
                None => rsx! { p { role: "status", "Loading browser push status..." } },
                Some(Err(ApiError::Forbidden)) => rsx! {
                    p { class: "muted", "Sign in with full account access to manage browser push devices." }
                },
                Some(Err(err)) => rsx! {
                    p { role: "alert", class: "error", "{err}" }
                    button { r#type: "button", onclick: move |_| refresh += 1, "Retry" }
                },
                Some(Ok((config, _, _))) if !config.enabled => rsx! {
                    p { class: "muted", "Browser Web Push is disabled on this server." }
                },
                Some(Ok((config, subscriptions, browser))) => {
                    let vapid_key = config.vapid_public_key.clone().unwrap_or_default();
                    let this_device_sub = subscriptions
                        .iter()
                        .find(|sub| is_this_device(sub, browser, local_device_id()))
                        .cloned();
                    let enable_client = client.clone();
                    let test_client = client.clone();
                    let enable_disabled = busy()
                        || !browser.supported
                        || vapid_key.is_empty()
                        || browser.permission == PermissionState::Denied;
                    let test_disabled = busy() || subscriptions.is_empty();
                    rsx! {
                        div { class: "push-status-row",
                            span { class: "push-status-label", "Browser permission" }
                            span { class: "push-status-value", "{browser.permission.label()}" }
                            if this_device_sub.is_some() {
                                span { class: "push-device-badge", "Enabled on this device" }
                            }
                        }
                        if browser.permission == PermissionState::Denied {
                            p { class: "muted", "Notifications are blocked for this origin. Allow them in your browser site settings and reload." }
                        } else if browser.permission == PermissionState::InsecureContext {
                            p { class: "muted", "Open Gatehouse over HTTPS (or localhost in development) to enable browser push." }
                        }
                        div { class: "settings-actions push-actions",
                            button {
                                r#type: "button",
                                class: "primary",
                                disabled: enable_disabled,
                                onclick: move |_| {
                                    if busy() || vapid_key.is_empty() {
                                        return;
                                    }
                                    let api = enable_client.clone();
                                    let key = vapid_key.clone();
                                    busy.set(true);
                                    error_msg.set(String::new());
                                    status_msg.set(String::new());
                                    spawn(async move {
                                        match subscribe_browser_push(&key).await {
                                            Ok((request, _fp)) => {
                                                match api.create_push_subscription(&request).await {
                                                    Ok(summary) => {
                                                        save_push_device_id(actor, summary.id);
                                                        local_device_id.set(Some(summary.id));
                                                        status_msg.set("Browser push enabled for this device.".into());
                                                        refresh += 1;
                                                    }
                                                    Err(err) => error_msg.set(err.to_string()),
                                                }
                                            }
                                            Err(err) => error_msg.set(err),
                                        }
                                        busy.set(false);
                                    });
                                },
                                if this_device_sub.is_some() {
                                    "Refresh this device"
                                } else {
                                    "Enable on this device"
                                }
                            }
                            button {
                                r#type: "button",
                                disabled: test_disabled,
                                onclick: move |_| {
                                    if busy() {
                                        return;
                                    }
                                    let api = test_client.clone();
                                    busy.set(true);
                                    error_msg.set(String::new());
                                    status_msg.set(String::new());
                                    spawn(async move {
                                        match api.send_test_push().await {
                                            Ok(res) => {
                                                let msg = format!(
                                                    "Test push sent to {} device(s) ({} failed, {} pruned).",
                                                    res.sent, res.failed, res.pruned
                                                );
                                                status_msg.set(msg);
                                                if res.pruned > 0 {
                                                    refresh += 1;
                                                }
                                            }
                                            Err(ApiError::RateLimited) => {
                                                error_msg.set("Test notification limit reached. Wait a minute before trying again.".into());
                                            }
                                            Err(err) => error_msg.set(err.to_string()),
                                        }
                                        busy.set(false);
                                    });
                                },
                                "Send test notification"
                            }
                        }
                        if !status_msg().is_empty() {
                            p { role: "status", class: "push-feedback", "{status_msg}" }
                        }
                        if !error_msg().is_empty() {
                            p { role: "alert", class: "error", "{error_msg}" }
                        }
                        div { class: "push-devices",
                            h4 { "Registered devices ({subscriptions.len()})" }
                            if subscriptions.is_empty() {
                                p { class: "muted", "No devices are registered for browser push yet." }
                            } else {
                                ul { class: "push-device-list",
                                    for sub in subscriptions {
                                        {
                                            let is_current = is_this_device(sub, browser, local_device_id());
                                            let sub_id = sub.id;
                                            let del_client = client.clone();
                                            rsx! {
                                                li { key: "{sub.id}", class: "push-device-row",
                                                    div { class: "push-device-meta",
                                                        strong { "{sub.label}" }
                                                        if is_current {
                                                            span { class: "push-device-badge", "This device" }
                                                        }
                                                        span { class: "push-device-host", "{sub.endpoint_host}" }
                                                    }
                                                    button {
                                                        r#type: "button",
                                                        disabled: busy(),
                                                        onclick: move |_| {
                                                            if busy() {
                                                                return;
                                                            }
                                                            let api = del_client.clone();
                                                            busy.set(true);
                                                            error_msg.set(String::new());
                                                            status_msg.set(String::new());
                                                            spawn(async move {
                                                                match api.delete_push_subscription(sub_id).await {
                                                                    Ok(()) => {
                                                                        if is_current {
                                                                            let _ = unsubscribe_local_push().await;
                                                                            clear_push_device_id(actor);
                                                                            local_device_id.set(None);
                                                                        }
                                                                        status_msg.set("Device removed.".into());
                                                                        refresh += 1;
                                                                    }
                                                                    Err(err) => error_msg.set(err.to_string()),
                                                                }
                                                                busy.set(false);
                                                            });
                                                        },
                                                        "Remove"
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn is_this_device(
    sub: &WebPushSubscriptionSummary,
    browser: &BrowserPushStatus,
    cached_id: Option<RequestId>,
) -> bool {
    browser
        .current_fingerprint
        .as_deref()
        .is_some_and(|fp| fp == sub.endpoint_fingerprint)
        || cached_id == Some(sub.id)
}
