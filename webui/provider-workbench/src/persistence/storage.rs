//! Browser `localStorage` namespace, quota-safe storage trait, and `pagehide` flush hook.

use gatehouse_wire::{ActorId, RequestId};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};

pub const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageError {
    QuotaExceeded,
    Unavailable,
}

/// Abstract key-value storage backend enabling native unit tests without a browser DOM.
pub trait StorageBackend {
    fn get(&self, key: &str) -> Option<String>;
    fn set(&mut self, key: &str, value: &str) -> Result<(), StorageError>;
    fn remove(&mut self, key: &str);
}

pub fn key_composer_drafts(actor_id: ActorId) -> String {
    format!("gatehouse.v1.{actor_id}.composer_drafts")
}

pub fn key_composer_stash(actor_id: ActorId) -> String {
    format!("gatehouse.v1.{actor_id}.composer_stash")
}

pub fn key_launch_prefs(actor_id: ActorId) -> String {
    format!("gatehouse.v1.{actor_id}.launch_prefs")
}

pub fn key_file_drafts(actor_id: ActorId) -> String {
    format!("gatehouse.v1.{actor_id}.file_drafts")
}

pub fn key_push_device_id(actor_id: ActorId) -> String {
    format!("gatehouse.v1.{actor_id}.push_device_id")
}

/// Thin `window.localStorage` backend that maps browser quota exceptions to `StorageError`.
#[derive(Default)]
pub struct BrowserStorage;

impl BrowserStorage {
    fn raw() -> Option<web_sys::Storage> {
        web_sys::window()?.local_storage().ok()?
    }
}

impl StorageBackend for BrowserStorage {
    fn get(&self, key: &str) -> Option<String> {
        Self::raw()?.get_item(key).ok()?
    }

    fn set(&mut self, key: &str, value: &str) -> Result<(), StorageError> {
        let Some(store) = Self::raw() else {
            return Err(StorageError::Unavailable);
        };
        store.set_item(key, value).map_err(|err| {
            if is_quota_error(&err) {
                StorageError::QuotaExceeded
            } else {
                StorageError::Unavailable
            }
        })
    }

    fn remove(&mut self, key: &str) {
        if let Some(store) = Self::raw() {
            let _ = store.remove_item(key);
        }
    }
}

fn is_quota_error(err: &JsValue) -> bool {
    let name = js_sys::Reflect::get(err, &JsValue::from_str("name"))
        .ok()
        .and_then(|v| v.as_string())
        .unwrap_or_default();
    if name == "QuotaExceededError" || name == "NS_ERROR_DOM_QUOTA_REACHED" {
        return true;
    }
    let code = js_sys::Reflect::get(err, &JsValue::from_str("code"))
        .ok()
        .and_then(|v| v.as_f64());
    matches!(code, Some(c) if (c - 22.0).abs() < f64::EPSILON || (c - 1014.0).abs() < f64::EPSILON)
}

/// Current epoch timestamp in milliseconds, using `Date.now()` on wasm and `SystemTime` natively.
pub fn now_ms() -> u64 {
    #[cfg(target_arch = "wasm32")]
    {
        let raw = js_sys::Date::now();
        if raw.is_finite() && raw >= 0.0 {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            return raw as u64;
        }
        0
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .and_then(|d| u64::try_from(d.as_millis()).ok())
            .unwrap_or(0)
    }
}

/// Removes all persisted Gatehouse workbench state for `actor_id` on explicit sign-out.
pub fn clear_user_persistence(actor_id: ActorId) {
    let mut storage = BrowserStorage;
    clear_user_persistence_with(&mut storage, actor_id);
}

pub fn clear_user_persistence_with(backend: &mut impl StorageBackend, actor_id: ActorId) {
    for key in [
        key_composer_drafts(actor_id),
        key_composer_stash(actor_id),
        key_launch_prefs(actor_id),
        key_file_drafts(actor_id),
        key_push_device_id(actor_id),
    ] {
        backend.remove(&key);
    }
}

pub fn load_push_device_id(actor_id: ActorId) -> Option<RequestId> {
    load_push_device_id_with(&BrowserStorage, actor_id)
}

pub fn load_push_device_id_with(
    backend: &impl StorageBackend,
    actor_id: ActorId,
) -> Option<RequestId> {
    backend
        .get(&key_push_device_id(actor_id))?
        .trim()
        .parse::<RequestId>()
        .ok()
}

pub fn save_push_device_id(actor_id: ActorId, id: RequestId) {
    let mut storage = BrowserStorage;
    save_push_device_id_with(&mut storage, actor_id, id);
}

pub fn save_push_device_id_with(
    backend: &mut impl StorageBackend,
    actor_id: ActorId,
    id: RequestId,
) {
    let _ = backend.set(&key_push_device_id(actor_id), &id.to_string());
}

pub fn clear_push_device_id(actor_id: ActorId) {
    let mut storage = BrowserStorage;
    clear_push_device_id_with(&mut storage, actor_id);
}

pub fn clear_push_device_id_with(backend: &mut impl StorageBackend, actor_id: ActorId) {
    backend.remove(&key_push_device_id(actor_id));
}

/// Truncates `text` to at most `max_bytes` on a UTF-8 char boundary.
pub(super) fn clamp_utf8(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

/// Flushes pending debounced edits synchronously on `pagehide` and `beforeunload`.
pub struct PageFlushListener {
    window: Option<web_sys::Window>,
    callback: Closure<dyn FnMut(web_sys::Event)>,
}

impl PageFlushListener {
    pub fn new(mut on_flush: impl FnMut() + 'static) -> Self {
        let callback = Closure::wrap(
            Box::new(move |_: web_sys::Event| on_flush()) as Box<dyn FnMut(web_sys::Event)>
        );
        let window = web_sys::window().filter(|window| {
            let cb = callback.as_ref().unchecked_ref();
            let hide = window
                .add_event_listener_with_callback("pagehide", cb)
                .is_ok();
            let unload = window
                .add_event_listener_with_callback("beforeunload", cb)
                .is_ok();
            hide || unload
        });
        Self { window, callback }
    }
}

impl Drop for PageFlushListener {
    fn drop(&mut self) {
        if let Some(window) = &self.window {
            let cb = self.callback.as_ref().unchecked_ref();
            let _ = window.remove_event_listener_with_callback("pagehide", cb);
            let _ = window.remove_event_listener_with_callback("beforeunload", cb);
        }
    }
}
