//! Terminal selection extraction, Markdown fencing, and live `selectionchange` tracking.

use gatehouse_wire::RequestId;
use wasm_bindgen::{JsCast, closure::Closure};

pub const MAX_TERMINAL_SELECTION_BYTES: usize = 16_384;

/// Formats selected terminal text with tab/pane attribution and collision-safe backtick fencing.
pub fn format_terminal_selection(
    tab_number: usize,
    pane_number: usize,
    total_panes: usize,
    raw: &str,
) -> Option<String> {
    let lines: Vec<&str> = raw.lines().map(str::trim_end).collect();
    let start = lines.iter().position(|line| !line.is_empty())?;
    let end = lines.iter().rposition(|line| !line.is_empty())?;
    let cleaned = lines[start..=end].join("\n");
    if cleaned.trim().is_empty() {
        return None;
    }

    let body = if cleaned.len() > MAX_TERMINAL_SELECTION_BYTES {
        let cut = floor_char_boundary(&cleaned, MAX_TERMINAL_SELECTION_BYTES);
        format!("{}\n… [truncated]", &cleaned[..cut])
    } else {
        cleaned
    };

    let fence = "`".repeat(longest_backtick_run(&body).saturating_add(1).max(3));
    let origin = if total_panes > 1 {
        format!("From Terminal {tab_number} (pane {pane_number}):")
    } else {
        format!("From Terminal {tab_number}:")
    };
    Some(format!("{origin}\n{fence}\n{body}\n{fence}"))
}

fn longest_backtick_run(text: &str) -> usize {
    let mut best = 0_usize;
    let mut current = 0_usize;
    for byte in text.bytes() {
        if byte == b'`' {
            current += 1;
            if current > best {
                best = current;
            }
        } else {
            current = 0;
        }
    }
    best
}

fn floor_char_boundary(text: &str, max_bytes: usize) -> usize {
    let mut index = max_bytes.min(text.len());
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

/// Returns the non-empty DOM selection text when both endpoints lie inside this terminal screen.
pub(crate) fn screen_selection(terminal_id: RequestId) -> Option<String> {
    let window = web_sys::window()?;
    let document = window.document()?;
    let screen = document.get_element_by_id(&format!("terminal-screen-{terminal_id}"))?;
    let selection = window.get_selection().ok().flatten()?;
    if selection.is_collapsed() {
        return None;
    }
    let anchor = selection.anchor_node()?;
    let focus = selection.focus_node()?;
    if !screen.contains(Some(&anchor)) || !screen.contains(Some(&focus)) {
        return None;
    }
    let text = selection.to_string().as_string()?;
    (!text.trim().is_empty()).then_some(text)
}

/// Moves focus to the active chat composer textarea when present.
pub(crate) fn focus_composer() {
    if let Some(el) = web_sys::window()
        .and_then(|window| window.document())
        .and_then(|doc| doc.get_element_by_id("composer-message"))
        .and_then(|el| el.dyn_into::<web_sys::HtmlElement>().ok())
    {
        let _ = el.focus();
    }
}

/// RAII document `selectionchange` listener keeping terminal selection button state synchronized.
pub(crate) struct SelectionListener {
    closure: Option<Closure<dyn FnMut()>>,
}

impl SelectionListener {
    pub(crate) fn new(on_change: impl FnMut() + 'static) -> Self {
        let Some(document) = web_sys::window().and_then(|window| window.document()) else {
            return Self { closure: None };
        };
        let closure = Closure::wrap(Box::new(on_change) as Box<dyn FnMut()>);
        let _ = document
            .add_event_listener_with_callback("selectionchange", closure.as_ref().unchecked_ref());
        Self {
            closure: Some(closure),
        }
    }
}

impl Drop for SelectionListener {
    fn drop(&mut self) {
        if let Some(closure) = self.closure.take()
            && let Some(document) = web_sys::window().and_then(|window| window.document())
        {
            let _ = document.remove_event_listener_with_callback(
                "selectionchange",
                closure.as_ref().unchecked_ref(),
            );
        }
    }
}
