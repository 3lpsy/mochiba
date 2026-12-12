//! PWA service worker registration, notification-click navigation, and sign-out push cleanup.

use gatehouse_webui_api::Client;
use gatehouse_wire::ActorId;
use mochiba_webui_provider_workbench::load_push_device_id;
use sha2::{Digest, Sha256};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use wasm_bindgen_futures::JsFuture;

const SERVICE_WORKER_URL: &str = "/sw.js";
const NAVIGATE_MESSAGE_TYPE: &str = "gatehouse:navigate";

/// Returns `navigator.serviceWorker` only when present and supported in this browser context.
fn service_worker_container() -> Option<web_sys::ServiceWorkerContainer> {
    let navigator = web_sys::window()?.navigator();
    let raw = js_sys::Reflect::get(&navigator, &JsValue::from_str("serviceWorker")).ok()?;
    if raw.is_undefined() || raw.is_null() {
        return None;
    }
    raw.dyn_into::<web_sys::ServiceWorkerContainer>().ok()
}

/// Registers `/sw.js` once on startup; safely no-ops in unsupported or insecure contexts.
pub fn register_service_worker() {
    let Some(container) = service_worker_container() else {
        return;
    };
    let promise = container.register(SERVICE_WORKER_URL);
    wasm_bindgen_futures::spawn_local(async move {
        let _ = JsFuture::from(promise).await;
    });
}

/// Best-effort deletes the current device's server push subscription and unsubscribes locally
/// before explicit sign-out invalidates the session cookie.
pub async fn cleanup_push_on_sign_out(client: &Client, actor_id: ActorId) {
    let cached_id = load_push_device_id(actor_id);
    if let Some(sub_id) = cached_id {
        let _ = client.delete_push_subscription(sub_id).await;
    }
    let Some(subscription) = active_browser_push_subscription().await else {
        return;
    };
    let fingerprint = endpoint_fingerprint(&subscription.endpoint());
    if let Ok(list) = client.push_subscriptions().await {
        for sub in list.subscriptions {
            if sub.endpoint_fingerprint == fingerprint && Some(sub.id) != cached_id {
                let _ = client.delete_push_subscription(sub.id).await;
            }
        }
    }
    if let Ok(promise) = subscription.unsubscribe() {
        let _ = JsFuture::from(promise).await;
    }
}

async fn active_browser_push_subscription() -> Option<web_sys::PushSubscription> {
    let sw = service_worker_container()?;
    let reg_val = JsFuture::from(sw.get_registration()).await.ok()?;
    if reg_val.is_undefined() || reg_val.is_null() {
        return None;
    }
    let reg = reg_val
        .dyn_into::<web_sys::ServiceWorkerRegistration>()
        .ok()?;
    let manager = reg.push_manager().ok()?;
    let promise = manager.get_subscription().ok()?;
    let sub_val = JsFuture::from(promise).await.ok()?;
    if sub_val.is_undefined() || sub_val.is_null() {
        return None;
    }
    sub_val.dyn_into::<web_sys::PushSubscription>().ok()
}

fn endpoint_fingerprint(endpoint: &str) -> String {
    let full = hex::encode(Sha256::digest(endpoint.as_bytes()));
    full.chars().take(16).collect()
}

/// Listens for `gatehouse:navigate` messages from `/sw.js` and removes the listener on drop.
pub struct ServiceWorkerNavigationListener {
    container: Option<web_sys::ServiceWorkerContainer>,
    callback: Closure<dyn FnMut(web_sys::MessageEvent)>,
}

impl ServiceWorkerNavigationListener {
    pub fn new(mut on_navigate: impl FnMut(String) + 'static) -> Self {
        let callback = Closure::wrap(Box::new(move |event: web_sys::MessageEvent| {
            if let Some(url) = extract_navigation_url(&event.data()) {
                on_navigate(url);
            }
        }) as Box<dyn FnMut(web_sys::MessageEvent)>);
        let container = service_worker_container().filter(|sw| {
            sw.add_event_listener_with_callback("message", callback.as_ref().unchecked_ref())
                .is_ok()
        });
        Self {
            container,
            callback,
        }
    }
}

impl Drop for ServiceWorkerNavigationListener {
    fn drop(&mut self) {
        if let Some(container) = &self.container {
            let _ = container.remove_event_listener_with_callback(
                "message",
                self.callback.as_ref().unchecked_ref(),
            );
        }
    }
}

fn extract_navigation_url(data: &JsValue) -> Option<String> {
    if !data.is_object() {
        return None;
    }
    let kind = js_sys::Reflect::get(data, &JsValue::from_str("type"))
        .ok()?
        .as_string()?;
    if kind != NAVIGATE_MESSAGE_TYPE {
        return None;
    }
    let url = js_sys::Reflect::get(data, &JsValue::from_str("url"))
        .ok()?
        .as_string()?;
    is_allowed_sw_url(&url).then_some(url)
}

fn is_allowed_sw_url(url: &str) -> bool {
    url == "/"
        || url == "/settings/me"
        || mochiba_webui_provider_workbench::navigation::session_from_path(url).is_some()
}
