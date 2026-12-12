//! Low-level Service Worker and `PushManager` DOM helpers with bounded readiness timeouts.

use futures_util::future::{Either, select};
use gloo_timers::future::TimeoutFuture;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

const SW_READY_TIMEOUT_MS: u32 = 10_000;

pub(super) async fn current_subscription(
    sw: &web_sys::ServiceWorkerContainer,
) -> Result<Option<web_sys::PushSubscription>, String> {
    let reg_val = JsFuture::from(sw.get_registration())
        .await
        .map_err(|_| "Could not inspect service worker registration.".to_owned())?;
    if reg_val.is_undefined() || reg_val.is_null() {
        return Ok(None);
    }
    let reg = reg_val
        .dyn_into::<web_sys::ServiceWorkerRegistration>()
        .map_err(|_| "Invalid service worker registration.".to_owned())?;
    let manager = reg
        .push_manager()
        .map_err(|_| "PushManager is unavailable.".to_owned())?;
    get_subscription(&manager).await
}

pub(super) async fn ready_push_manager(
    sw: &web_sys::ServiceWorkerContainer,
) -> Result<web_sys::PushManager, String> {
    JsFuture::from(sw.register("/sw.js"))
        .await
        .map_err(|err| format_js_error("Could not register service worker", &err))?;
    let ready_promise = sw
        .ready()
        .map_err(|_| "Service worker is not ready.".to_owned())?;
    let ready_fut = Box::pin(JsFuture::from(ready_promise));
    let timeout_fut = Box::pin(TimeoutFuture::new(SW_READY_TIMEOUT_MS));
    let reg_val = match select(ready_fut, timeout_fut).await {
        Either::Left((result, _)) => {
            result.map_err(|err| format_js_error("Service worker did not become ready", &err))?
        }
        Either::Right(_) => {
            return Err("Timed out waiting for the service worker to activate.".to_owned());
        }
    };
    let reg = reg_val
        .dyn_into::<web_sys::ServiceWorkerRegistration>()
        .map_err(|_| "Unexpected service worker registration.".to_owned())?;
    reg.push_manager()
        .map_err(|_| "PushManager is unavailable on this registration.".to_owned())
}

pub(super) async fn get_subscription(
    manager: &web_sys::PushManager,
) -> Result<Option<web_sys::PushSubscription>, String> {
    let promise = manager
        .get_subscription()
        .map_err(|_| "Could not read existing push subscription.".to_owned())?;
    let val = JsFuture::from(promise)
        .await
        .map_err(|_| "Could not read existing push subscription.".to_owned())?;
    if val.is_undefined() || val.is_null() {
        return Ok(None);
    }
    val.dyn_into::<web_sys::PushSubscription>()
        .map(Some)
        .map_err(|_| "Unexpected push subscription object.".to_owned())
}

pub(super) async fn subscribe_with_key(
    manager: &web_sys::PushManager,
    key_bytes: &[u8],
) -> Result<web_sys::PushSubscription, JsValue> {
    let options = web_sys::PushSubscriptionOptionsInit::new();
    options.set_user_visible_only(true);
    let key_array = js_sys::Uint8Array::from(key_bytes);
    options.set_application_server_key(&key_array.into());
    let promise = manager.subscribe_with_options(&options)?;
    let val = JsFuture::from(promise).await?;
    val.dyn_into::<web_sys::PushSubscription>()
}

pub(super) async fn unsubscribe_subscription(
    sub: &web_sys::PushSubscription,
) -> Result<(), String> {
    let promise = sub
        .unsubscribe()
        .map_err(|_| "Could not unsubscribe this browser.".to_owned())?;
    JsFuture::from(promise)
        .await
        .map(|_| ())
        .map_err(|_| "Could not unsubscribe this browser.".to_owned())
}

pub(super) fn service_worker_container(
    window: &web_sys::Window,
) -> Option<web_sys::ServiceWorkerContainer> {
    let raw =
        js_sys::Reflect::get(&window.navigator(), &JsValue::from_str("serviceWorker")).ok()?;
    if raw.is_undefined() || raw.is_null() {
        return None;
    }
    raw.dyn_into::<web_sys::ServiceWorkerContainer>().ok()
}

pub(super) fn is_global_defined(window: &web_sys::Window, name: &str) -> bool {
    js_sys::Reflect::get(window, &JsValue::from_str(name))
        .is_ok_and(|v| !v.is_undefined() && !v.is_null())
}

pub(super) fn is_invalid_state_error(err: &JsValue) -> bool {
    js_sys::Reflect::get(err, &JsValue::from_str("name"))
        .ok()
        .and_then(|v| v.as_string())
        .is_some_and(|name| name == "InvalidStateError")
}

pub(super) fn format_js_error(prefix: &str, err: &JsValue) -> String {
    let msg = js_sys::Reflect::get(err, &JsValue::from_str("message"))
        .ok()
        .and_then(|v| v.as_string())
        .unwrap_or_default();
    if msg.is_empty() {
        format!("{prefix}.")
    } else {
        format!("{prefix}: {msg}")
    }
}
