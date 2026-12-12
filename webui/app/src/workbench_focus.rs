//! Focus helpers and non-destructive composer draft appending for the workbench.

use std::collections::BTreeMap;

use gatehouse_wire::SessionId;
use wasm_bindgen::JsCast;

/// Appends a context snippet to the target session's composer draft without clobbering existing text.
pub(crate) fn append_to_draft(
    drafts: &mut BTreeMap<Option<SessionId>, String>,
    session: Option<SessionId>,
    snippet: &str,
) {
    let trimmed = snippet.trim();
    if trimmed.is_empty() {
        return;
    }
    let draft = drafts.entry(session).or_default();
    if !draft.is_empty() {
        draft.push_str("\n\n");
    }
    draft.push_str(trimmed);
}

/// Returns true when the active DOM element is the chat composer textarea.
pub(crate) fn is_composer_focused() -> bool {
    web_sys::window()
        .and_then(|window| window.document())
        .and_then(|doc| doc.active_element())
        .is_some_and(|el| el.id() == "composer-message")
}

/// Moves focus to the chat composer textarea when present in the DOM.
pub(crate) fn focus_composer() {
    if let Some(el) = web_sys::window()
        .and_then(|window| window.document())
        .and_then(|doc| doc.get_element_by_id("composer-message"))
        .and_then(|el| el.dyn_into::<web_sys::HtmlElement>().ok())
    {
        let _ = el.focus();
    }
}

/// Moves focus to the active terminal input or screen for `session` when explicitly requested.
pub(crate) fn focus_active_terminal(session: SessionId) {
    let Some(doc) = web_sys::window().and_then(|window| window.document()) else {
        return;
    };
    let selector = format!(
        "[data-terminal-session='{session}'] .terminal-grid:not(.terminal-tab-hidden) .terminal-screen"
    );
    if let Some(el) = doc
        .query_selector(&selector)
        .ok()
        .flatten()
        .and_then(|el| el.dyn_into::<web_sys::HtmlElement>().ok())
    {
        let _ = el.focus();
    }
}

/// Moves focus to a pending user-input reply field when present in the DOM.
pub(crate) fn focus_user_input_reply(request_id: gatehouse_wire::RequestId) {
    let Some(doc) = web_sys::window().and_then(|window| window.document()) else {
        return;
    };
    let selector = format!("[data-user-input-reply='{request_id}']");
    if let Some(el) = doc
        .query_selector(&selector)
        .ok()
        .flatten()
        .and_then(|el| el.dyn_into::<web_sys::HtmlElement>().ok())
    {
        let _ = el.focus();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_to_draft_preserves_existing_text_and_ignores_blank_snippets() {
        let mut drafts = BTreeMap::new();
        let session = Some(SessionId::new());

        append_to_draft(&mut drafts, session, "   \n  ");
        assert!(!drafts.contains_key(&session));

        append_to_draft(&mut drafts, session, "From Terminal 1:\n```\nerr\n```");
        assert_eq!(
            drafts.get(&session).map(String::as_str),
            Some("From Terminal 1:\n```\nerr\n```")
        );

        append_to_draft(&mut drafts, session, "src/lib.rs:12\ncheck this");
        assert_eq!(
            drafts.get(&session).map(String::as_str),
            Some("From Terminal 1:\n```\nerr\n```\n\nsrc/lib.rs:12\ncheck this")
        );
    }
}
