use super::model::{Axis, PanelSizes, Viewport};
use dioxus::prelude::*;
use std::collections::BTreeMap;
use wasm_bindgen::{JsCast, closure::Closure};
const STORAGE: &str = "mochiba.panel-sizes.v1";
pub(crate) fn viewport() -> Viewport {
    let window = web_sys::window();
    Viewport {
        width: window
            .as_ref()
            .and_then(|w| w.inner_width().ok())
            .and_then(|v| v.as_f64())
            .unwrap_or(1440.0),
        height: window
            .and_then(|w| w.inner_height().ok())
            .and_then(|v| v.as_f64())
            .unwrap_or(900.0),
    }
}
pub(super) type Preferences = BTreeMap<Axis, f64>;

fn load() -> Preferences {
    web_sys::window()
        .and_then(|w| w.local_storage().ok().flatten())
        .and_then(|s| s.get_item(STORAGE).ok().flatten())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub(super) fn persist(mut preferences: Signal<Preferences>, axis: Axis, value: Option<f64>) {
    let mut saved = preferences.write();
    match value {
        Some(value) => {
            saved.insert(axis, value);
        }
        None => {
            saved.remove(&axis);
        }
    }
    if let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten())
        && let Ok(json) = serde_json::to_string(&*saved)
    {
        let _ = storage.set_item(STORAGE, &json);
    }
}

fn resolve(saved: &Preferences) -> PanelSizes {
    let viewport = viewport();
    let mut sizes = PanelSizes::defaults(viewport);
    for (&axis, &value) in saved {
        sizes.set(axis, value, viewport);
    }
    sizes
}

pub fn use_panel_sizes() -> Signal<PanelSizes> {
    let preferences = use_context_provider(|| Signal::new(load()));
    let mut sizes = use_context_provider(|| Signal::new(resolve(&preferences.peek())));
    let _listener = use_hook(move || {
        std::rc::Rc::new(ResizeListener::new(move || {
            sizes.set(resolve(&preferences.peek()));
        }))
    });
    sizes
}
struct ResizeListener {
    window: Option<web_sys::Window>,
    callback: Closure<dyn FnMut()>,
}
impl ResizeListener {
    fn new(changed: impl FnMut() + 'static) -> Self {
        let callback = Closure::wrap(Box::new(changed) as Box<dyn FnMut()>);
        let window = web_sys::window().filter(|w| {
            w.add_event_listener_with_callback("resize", callback.as_ref().unchecked_ref())
                .is_ok()
        });
        Self { window, callback }
    }
}
impl Drop for ResizeListener {
    fn drop(&mut self) {
        if let Some(window) = &self.window {
            let _ = window.remove_event_listener_with_callback(
                "resize",
                self.callback.as_ref().unchecked_ref(),
            );
        }
    }
}
