use gatehouse_wire::{RequestId, SessionId};
use wasm_bindgen::JsCast;

pub(crate) fn dimensions(id: RequestId) -> Option<(u16, u16)> {
    let document = web_sys::window()?.document()?;
    let screen = document.get_element_by_id(&format!("terminal-screen-{id}"))?;
    let cell = document.get_element_by_id(&format!("terminal-measure-{id}"))?;
    let width = screen.client_width() - 12;
    let height = screen.client_height() - 12;
    let cell_width = cell.client_width();
    let cell_height = cell.client_height();
    if width <= 0 || height <= 0 || cell_width <= 0 || cell_height <= 0 {
        return None;
    }
    Some((
        u16::try_from((width * 10 / cell_width).clamp(1, 500)).ok()?,
        u16::try_from((height / cell_height).clamp(1, 500)).ok()?,
    ))
}
pub(crate) fn focus_tab(session: SessionId, index: usize) {
    if let Some(document) = web_sys::window().and_then(|window| window.document())
        && let Ok(Some(element)) = document.query_selector(&format!(
            "[data-terminal-session='{session}'] [role=tab]:nth-child({})",
            index + 1
        ))
        && let Some(element) = element.dyn_ref::<web_sys::HtmlElement>()
    {
        let _ = element.focus();
    }
}
