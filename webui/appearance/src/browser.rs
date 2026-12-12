use crate::theme::{Appearance, COLORS};
use wasm_bindgen::JsCast;
const STORAGE: &str = "mochiba.appearance";

fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok()?
}
pub(super) fn load() -> Appearance {
    storage()
        .and_then(|s| s.get_item(STORAGE).ok().flatten())
        .and_then(|s| serde_json::from_str::<Appearance>(&s).ok())
        .unwrap_or_default()
}
fn apply(theme: &Appearance) {
    let Some(document) = web_sys::window().and_then(|w| w.document()) else {
        return;
    };
    let Some(root) = document
        .document_element()
        .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok())
    else {
        return;
    };
    let _ = root.set_attribute("data-mode", theme.mode.key());
    let style = root.style();
    for (key, _) in COLORS {
        let name = format!("--custom-{}", key.trim_start_matches('-'));
        if let Some(value) = theme.colors.get(key).filter(|v| {
            v.strip_prefix('#').is_some_and(|s| {
                matches!(s.len(), 3 | 4 | 6 | 8) && s.bytes().all(|b| b.is_ascii_hexdigit())
            })
        }) {
            let _ = style.set_property(&name, value);
        } else {
            let _ = style.remove_property(&name);
        }
    }
}
pub fn initialize() {
    apply(&load());
}

pub(super) fn save(theme: &Appearance) {
    apply(theme);
    if let (Some(storage), Ok(json)) = (storage(), serde_json::to_string(theme)) {
        let _ = storage.set_item(STORAGE, &json);
    }
}
