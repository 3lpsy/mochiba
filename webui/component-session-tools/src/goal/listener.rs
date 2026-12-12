use wasm_bindgen::{JsCast, closure::Closure};

pub(super) struct GoalShortcut {
    window: Option<web_sys::Window>,
    callback: Closure<dyn FnMut(web_sys::CustomEvent)>,
}
impl GoalShortcut {
    pub(super) fn new(mut open: impl FnMut(String) + 'static) -> Self {
        let callback = Closure::wrap(Box::new(move |event: web_sys::CustomEvent| {
            event.prevent_default();
            open(event.detail().as_string().unwrap_or_default());
        }) as Box<dyn FnMut(web_sys::CustomEvent)>);
        let window = web_sys::window().filter(|w| {
            w.add_event_listener_with_callback("mochiba-goal", callback.as_ref().unchecked_ref())
                .is_ok()
        });
        Self { window, callback }
    }
}
impl Drop for GoalShortcut {
    fn drop(&mut self) {
        if let Some(w) = &self.window {
            let _ = w.remove_event_listener_with_callback(
                "mochiba-goal",
                self.callback.as_ref().unchecked_ref(),
            );
        }
    }
}
