use gatehouse_wire::{EnsureValid, ProfileId};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    Page(String),
    NewProfile,
    EditProfile(ProfileId),
    ViewProfile(ProfileId),
    EditRecord { page: String, id: String },
    Explain(String),
    GrantRecord { page: String, id: String },
    Record { page: String, id: String },
}
impl Route {
    pub fn page(&self) -> String {
        match self {
            Self::Page(page)
            | Self::GrantRecord { page, .. }
            | Self::Record { page, .. }
            | Self::EditRecord { page, .. }
            | Self::Explain(page) => page.clone(),
            _ => "profiles".into(),
        }
    }
    fn path(&self) -> String {
        match self {
            Self::Page(page) => format!("/settings/{page}"),
            Self::NewProfile => "/settings/profiles/new".into(),
            Self::EditProfile(id) => format!("/settings/profiles/{id}/edit"),
            Self::ViewProfile(id) => format!("/settings/profiles/{id}"),
            Self::EditRecord { page, id } => format!("/settings/{page}/{id}/edit"),
            Self::GrantRecord { page, id } => format!("/settings/{page}/{id}/grants"),
            Self::Explain(page) => format!("/explain/{page}"),
            Self::Record { page, id } => format!("/settings/{page}/{id}"),
        }
    }
}
fn is_page(page: &str) -> bool {
    matches!(
        page,
        "profiles"
            | "agent-tools"
            | "workspaces"
            | "git-connections"
            | "workflows"
            | "networking"
            | "mcp-servers"
            | "me"
            | "skills"
            | "secrets"
            | "providers"
            | "accounts"
            | "assets"
            | "usage"
            | "ratecards"
            | "machines"
            | "runtimes"
            | "credentials"
            | "teams"
            | "users"
    )
}
fn parse(path: &str) -> Option<Route> {
    if let Some(page) = path.strip_prefix("/explain/") {
        return is_page(page).then(|| Route::Explain(page.into()));
    }
    let path = path.strip_prefix("/settings/")?;
    if matches!(path, "password" | "tokens") {
        return Some(Route::Record {
            page: "me".into(),
            id: "security".into(),
        });
    }
    if matches!(path, "appearance" | "keybindings") {
        return Some(Route::Page(path.into()));
    }
    let mut pieces = path.split('/');
    let page = pieces.next()?;
    if !is_page(page) {
        return None;
    }
    let Some(id) = pieces.next() else {
        return Some(Route::Page(page.into()));
    };
    let action = pieces.next();
    if pieces.next().is_some()
        || action.is_some_and(|action| {
            action != "edit" && !(action == "grants" && matches!(page, "credentials" | "secrets"))
        })
        || id.is_empty()
        || id.len() > if page == "networking" { 135 } else { 128 }
        || !id
            .bytes()
            .all(|v| v.is_ascii_alphanumeric() || b"_-".contains(&v))
    {
        return None;
    }
    if page == "runtimes" && (action.is_some() || !crate::runtime_ids::is_known(id)) {
        return None;
    }
    if page == "me" {
        return (action.is_none() && matches!(id, "info" | "security")).then(|| Route::Record {
            page: page.into(),
            id: id.into(),
        });
    }
    if page == "profiles" {
        if id == "new" {
            return action.is_none().then_some(Route::NewProfile);
        }
        let id = id.parse::<ProfileId>().ok()?;
        id.ensure_valid().ok()?;
        return Some(if action.is_some() {
            Route::EditProfile(id)
        } else {
            Route::ViewProfile(id)
        });
    }
    if id == "new" && action.is_some() {
        return None;
    }
    Some(if action == Some("grants") {
        Route::GrantRecord {
            page: page.into(),
            id: id.into(),
        }
    } else if action.is_some() {
        Route::EditRecord {
            page: page.into(),
            id: id.into(),
        }
    } else {
        Route::Record {
            page: page.into(),
            id: id.into(),
        }
    })
}
pub fn open_explanation(page: &str) -> Result<(), String> {
    if !is_page(page) {
        return Err("Unknown concept.".into());
    }
    navigate(&Route::Explain(page.into()))
}
pub fn current() -> Route {
    location().unwrap_or_else(|| Route::Page("profiles".into()))
}
fn location() -> Option<Route> {
    parse(&web_sys::window()?.location().pathname().ok()?)
}
pub fn is_settings_location() -> bool {
    location().is_some()
}
pub fn open_settings_page(page: &str) -> Result<(), String> {
    let route = parse(&format!("/settings/{page}")).ok_or("Unknown settings page.")?;
    navigate(&route)
}
pub fn open_settings() -> Result<(), String> {
    navigate(&Route::Page("profiles".into()))
}
pub fn navigate(route: &Route) -> Result<(), String> {
    let window = web_sys::window().ok_or("Browser navigation is unavailable.")?;
    let path = route.path();
    if window.location().pathname().ok().as_deref() != Some(&path) {
        window
            .history()
            .and_then(|history| history.push_state_with_url(&JsValue::NULL, "", Some(&path)))
            .map_err(|_| "Could not update the settings URL.")?;
        window
            .dispatch_event(
                &web_sys::Event::new("popstate").map_err(|_| "Could not update settings.")?,
            )
            .map_err(|_| "Could not update settings.")?;
    }
    Ok(())
}
pub struct Listener {
    window: Option<web_sys::Window>,
    callback: Closure<dyn FnMut(web_sys::Event)>,
}
impl Listener {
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
impl Drop for Listener {
    fn drop(&mut self) {
        if let Some(window) = &self.window {
            let _ = window.remove_event_listener_with_callback(
                "popstate",
                self.callback.as_ref().unchecked_ref(),
            );
        }
    }
}
#[cfg(test)]
mod tests;
