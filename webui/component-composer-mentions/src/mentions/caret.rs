use wasm_bindgen::JsCast;

fn textarea() -> Option<web_sys::HtmlTextAreaElement> {
    web_sys::window()?
        .document()?
        .get_element_by_id("composer-message")?
        .dyn_into()
        .ok()
}
pub(super) fn position(text: &str) -> Option<usize> {
    let area = textarea()?;
    let start = area.selection_start().ok()??;
    if area.selection_end().ok()?? != start {
        return None;
    }
    let mut utf16 = 0;
    for (byte, c) in text.char_indices() {
        if utf16 == start {
            return Some(byte);
        }
        utf16 += u32::try_from(c.len_utf16()).ok()?;
    }
    (utf16 == start).then_some(text.len())
}
pub(super) fn place(text: &str, byte: usize) {
    if let Some(area) = textarea() {
        area.set_value(text);
        let pos = u32::try_from(text[..byte].encode_utf16().count()).unwrap_or(u32::MAX);
        let _ = area.focus();
        let _ = area.set_selection_range(pos, pos);
    }
}
pub(super) fn menu_style() -> String {
    let Some(area) = textarea() else {
        return String::new();
    };
    let rect = area.get_bounding_client_rect();
    let viewport_height = web_sys::window()
        .and_then(|w| w.inner_height().ok())
        .and_then(|v| v.as_f64())
        .unwrap_or(720.0);
    format!(
        "left:{}px;bottom:{}px;width:{}px;max-height:{}px",
        rect.left().max(8.0),
        (viewport_height - rect.top() + 4.0).max(0.0),
        rect.width().clamp(0.0, 380.0),
        (rect.top() - 12.0).clamp(0.0, 240.0)
    )
}
