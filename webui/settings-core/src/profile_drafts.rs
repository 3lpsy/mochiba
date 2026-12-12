use gatehouse_webui_api::{Document, Profile};
use std::collections::BTreeMap;
#[derive(Clone, Default)]
pub struct ProfileDrafts(pub BTreeMap<String, ProfileDraft>);
#[derive(Clone)]
pub struct ProfileDraft {
    pub record: Document<Profile>,
    pub baseline: Profile,
    pub roots: String,
}

use wasm_bindgen::{JsCast, closure::Closure};
pub struct ReloadGuard {
    window: Option<web_sys::Window>,
    callback: Closure<dyn FnMut(web_sys::BeforeUnloadEvent)>,
}
impl ReloadGuard {
    pub fn new(is_dirty: impl Fn() -> bool + 'static) -> Self {
        let callback = Closure::wrap(Box::new(move |event: web_sys::BeforeUnloadEvent| {
            if is_dirty() {
                event.prevent_default();
                event.set_return_value("");
            }
        }) as Box<dyn FnMut(web_sys::BeforeUnloadEvent)>);
        let window = web_sys::window().filter(|window| {
            window
                .add_event_listener_with_callback("beforeunload", callback.as_ref().unchecked_ref())
                .is_ok()
        });
        Self { window, callback }
    }
}
impl Drop for ReloadGuard {
    fn drop(&mut self) {
        if let Some(window) = &self.window {
            let _ = window.remove_event_listener_with_callback(
                "beforeunload",
                self.callback.as_ref().unchecked_ref(),
            );
        }
    }
}

impl ProfileDrafts {
    pub fn is_dirty(&self) -> bool {
        self.0.values().any(|draft| {
            draft.record.value != draft.baseline
                || draft.roots != draft.baseline.workspace_roots.join("\n")
        })
    }
}
