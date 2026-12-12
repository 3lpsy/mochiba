use std::collections::BTreeMap;

use gatehouse_wire::{ActorId, EnsureValid, SessionId};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::layout::Layout;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedTerminals {
    pub sessions: BTreeMap<SessionId, bool>,
    pub font_size: u16,
}
impl Default for SavedTerminals {
    fn default() -> Self {
        Self {
            sessions: BTreeMap::new(),
            font_size: 13,
        }
    }
}
impl SavedTerminals {
    pub fn load(actor: ActorId) -> Self {
        read::<Self>(&preferences_key(actor))
            .filter(Self::is_valid)
            .unwrap_or_default()
    }
    pub fn save(&self, actor: ActorId) {
        if self.is_valid() {
            write(&preferences_key(actor), self);
        }
    }
    pub fn clear(actor: ActorId) {
        for session in Self::load(actor).sessions.keys() {
            clear_layout(actor, *session);
        }
        remove(&preferences_key(actor));
    }
    fn is_valid(&self) -> bool {
        (9..=24).contains(&self.font_size)
            && self.sessions.len() <= 32
            && self.sessions.keys().all(|id| id.ensure_valid().is_ok())
    }
}

pub(crate) fn load_layout(actor: ActorId, session: SessionId) -> Option<Layout> {
    read::<Layout>(&layout_key(actor, session)).filter(Layout::is_valid)
}
pub(crate) fn save_layout(actor: ActorId, session: SessionId, layout: &Layout) {
    if layout.tabs.is_empty() {
        clear_layout(actor, session);
    } else if layout.is_valid() {
        write(&layout_key(actor, session), layout);
    }
}
pub(crate) fn clear_layout(actor: ActorId, session: SessionId) {
    remove(&layout_key(actor, session));
}
fn preferences_key(actor: ActorId) -> String {
    format!("mochiba.terminals.v1:{actor}")
}
fn layout_key(actor: ActorId, session: SessionId) -> String {
    format!("mochiba.terminal-layout.v1:{actor}:{session}")
}
fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.session_storage().ok().flatten()
}
fn read<T: DeserializeOwned>(key: &str) -> Option<T> {
    let value = storage()?.get_item(key).ok().flatten()?;
    if value.len() > 32 * 1024 {
        return None;
    }
    serde_json::from_str(&value).ok()
}
fn write(key: &str, value: &impl Serialize) {
    if let Some(storage) = storage()
        && let Ok(value) = serde_json::to_string(value)
        && value.len() <= 32 * 1024
    {
        let _ = storage.set_item(key, &value);
    }
}
fn remove(key: &str) {
    if let Some(storage) = storage() {
        let _ = storage.remove_item(key);
    }
}
