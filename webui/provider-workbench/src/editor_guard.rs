use dioxus::prelude::*;
use wasm_bindgen::{JsCast, closure::Closure};

pub struct UnloadGuard(Closure<dyn FnMut(web_sys::BeforeUnloadEvent)>);
impl UnloadGuard {
    pub fn new(draft: Signal<String>, baseline: Signal<String>) -> Self {
        let callback = Closure::new(move |event: web_sys::BeforeUnloadEvent| {
            if *draft.peek() != *baseline.peek() {
                event.prevent_default();
                event.set_return_value("");
            }
        });
        if let Some(window) = web_sys::window() {
            let _ = window.add_event_listener_with_callback(
                "beforeunload",
                callback.as_ref().unchecked_ref(),
            );
        }
        Self(callback)
    }
}
impl Drop for UnloadGuard {
    fn drop(&mut self) {
        if let Some(window) = web_sys::window() {
            let _ = window.remove_event_listener_with_callback(
                "beforeunload",
                self.0.as_ref().unchecked_ref(),
            );
        }
    }
}
