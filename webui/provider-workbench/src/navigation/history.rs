use gatehouse_wire::{EnsureValid, SessionId};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};

pub fn session_from_path(path: &str) -> Option<SessionId> {
    path.strip_prefix("/sessions/")
        .filter(|value| !value.is_empty() && !value.contains('/'))
        .and_then(|value| value.parse::<SessionId>().ok())
        .filter(|id| id.ensure_valid().is_ok())
}
pub fn current_session() -> Option<SessionId> {
    web_sys::window()
        .and_then(|window| window.location().pathname().ok())
        .and_then(|path| session_from_path(&path))
}
pub fn push_session(session: Option<SessionId>) -> Result<(), String> {
    let path = session.map_or_else(|| "/".into(), |session| format!("/sessions/{session}"));
    let window = web_sys::window().ok_or("Browser navigation is unavailable.")?;
    if window.location().pathname().ok().as_deref() == Some(&path) {
        return Ok(());
    }
    window
        .history()
        .and_then(|history| history.push_state_with_url(&JsValue::NULL, "", Some(&path)))
        .map_err(|_| "Could not update the session URL.".into())
}

pub struct HistoryListener {
    window: Option<web_sys::Window>,
    callback: Closure<dyn FnMut(web_sys::Event)>,
}
impl HistoryListener {
    pub fn new(mut changed: impl FnMut() + 'static) -> Self {
        let callback = Closure::wrap(
            Box::new(move |_: web_sys::Event| changed()) as Box<dyn FnMut(web_sys::Event)>
        );
        let window = web_sys::window().filter(|window| {
            window
                .add_event_listener_with_callback("popstate", callback.as_ref().unchecked_ref())
                .is_ok()
        });
        Self { window, callback }
    }
}
impl Drop for HistoryListener {
    fn drop(&mut self) {
        if let Some(window) = &self.window {
            let _ = window.remove_event_listener_with_callback(
                "popstate",
                self.callback.as_ref().unchecked_ref(),
            );
        }
    }
}
