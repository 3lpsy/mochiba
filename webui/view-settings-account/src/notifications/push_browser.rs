//! Browser Push API bindings: permission checks, VAPID rotation handling, and unsubscribe.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use gatehouse_wire::{CreateWebPushSubscriptionRequest, WebPushSubscriptionKeys};
use wasm_bindgen_futures::JsFuture;

use super::push_dom::{
    current_subscription, format_js_error, get_subscription, is_global_defined,
    is_invalid_state_error, ready_push_manager, service_worker_container, subscribe_with_key,
    unsubscribe_subscription,
};
pub(crate) use super::push_helpers::{BrowserPushStatus, PermissionState};
use super::push_helpers::{decode_vapid_public_key, endpoint_fingerprint, label_from_user_agent};

/// Inspects browser push capability, current permission, and active subscription fingerprint.
pub(crate) async fn inspect_browser_push_status() -> BrowserPushStatus {
    let Some(window) = web_sys::window() else {
        return BrowserPushStatus {
            supported: false,
            permission: PermissionState::Unsupported,
            current_fingerprint: None,
        };
    };
    if !window.is_secure_context() {
        return BrowserPushStatus {
            supported: false,
            permission: PermissionState::InsecureContext,
            current_fingerprint: None,
        };
    }
    let Some(sw) = service_worker_container(&window) else {
        return BrowserPushStatus {
            supported: false,
            permission: PermissionState::Unsupported,
            current_fingerprint: None,
        };
    };
    if !is_global_defined(&window, "Notification") || !is_global_defined(&window, "PushManager") {
        return BrowserPushStatus {
            supported: false,
            permission: PermissionState::Unsupported,
            current_fingerprint: None,
        };
    }
    let permission = match web_sys::Notification::permission() {
        web_sys::NotificationPermission::Granted => PermissionState::Granted,
        web_sys::NotificationPermission::Denied => PermissionState::Denied,
        _ => PermissionState::Default,
    };
    let current_fingerprint = current_subscription(&sw)
        .await
        .ok()
        .flatten()
        .map(|sub| endpoint_fingerprint(&sub.endpoint()));
    BrowserPushStatus {
        supported: true,
        permission,
        current_fingerprint,
    }
}

/// Requests notification permission, handles rotated VAPID keys, and returns the wire payload.
pub(crate) async fn subscribe_browser_push(
    vapid_public_key: &str,
) -> Result<(CreateWebPushSubscriptionRequest, String), String> {
    let key_bytes = decode_vapid_public_key(vapid_public_key)?;
    let window = web_sys::window().ok_or_else(|| "Browser window is unavailable.".to_owned())?;
    if !window.is_secure_context() {
        return Err("Browser push notifications require HTTPS.".to_owned());
    }
    let sw = service_worker_container(&window)
        .ok_or_else(|| "Service workers are unavailable in this browser.".to_owned())?;
    if !is_global_defined(&window, "Notification") || !is_global_defined(&window, "PushManager") {
        return Err("Push notifications are not supported by this browser.".to_owned());
    }

    let perm_promise = web_sys::Notification::request_permission()
        .map_err(|_| "Could not request notification permission.".to_owned())?;
    let perm_val = JsFuture::from(perm_promise)
        .await
        .map_err(|_| "Notification permission request failed.".to_owned())?;
    if perm_val.as_string().as_deref() != Some("granted") {
        return Err("Notification permission was not granted.".to_owned());
    }

    let manager = ready_push_manager(&sw).await?;
    if let Some(existing) = get_subscription(&manager).await? {
        let existing_key = existing
            .options()
            .application_server_key()
            .ok()
            .flatten()
            .map(|buf| js_sys::Uint8Array::new(&buf).to_vec());
        if existing_key.as_deref() != Some(key_bytes.as_slice()) {
            let _ = unsubscribe_subscription(&existing).await;
        }
    }

    let subscription = match subscribe_with_key(&manager, &key_bytes).await {
        Ok(sub) => sub,
        Err(err) if is_invalid_state_error(&err) => {
            if let Some(stale) = get_subscription(&manager).await? {
                let _ = unsubscribe_subscription(&stale).await;
            }
            subscribe_with_key(&manager, &key_bytes)
                .await
                .map_err(|e| format_js_error("Could not subscribe to push notifications", &e))?
        }
        Err(err) => {
            return Err(format_js_error(
                "Could not subscribe to push notifications",
                &err,
            ));
        }
    };

    let p256dh = subscription
        .get_key(web_sys::PushEncryptionKeyName::P256dh)
        .ok()
        .flatten()
        .map(|buf| URL_SAFE_NO_PAD.encode(js_sys::Uint8Array::new(&buf).to_vec()))
        .ok_or_else(|| "Browser did not expose a p256dh encryption key.".to_owned())?;
    let auth = subscription
        .get_key(web_sys::PushEncryptionKeyName::Auth)
        .ok()
        .flatten()
        .map(|buf| URL_SAFE_NO_PAD.encode(js_sys::Uint8Array::new(&buf).to_vec()))
        .ok_or_else(|| "Browser did not expose a push auth secret.".to_owned())?;
    let endpoint = subscription.endpoint();
    let fingerprint = endpoint_fingerprint(&endpoint);
    let ua = window.navigator().user_agent().unwrap_or_default();
    let label = label_from_user_agent(&ua);
    Ok((
        CreateWebPushSubscriptionRequest {
            endpoint,
            keys: WebPushSubscriptionKeys { p256dh, auth },
            label: Some(label),
        },
        fingerprint,
    ))
}

/// Unsubscribes the local browser push subscription if one exists.
pub(crate) async fn unsubscribe_local_push() -> Result<(), String> {
    let Some(window) = web_sys::window() else {
        return Ok(());
    };
    let Some(sw) = service_worker_container(&window) else {
        return Ok(());
    };
    if let Ok(Some(sub)) = current_subscription(&sw).await {
        unsubscribe_subscription(&sub).await?;
    }
    Ok(())
}
