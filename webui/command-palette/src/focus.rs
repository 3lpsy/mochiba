//! Focus context detection and shortcut gating so PTYs, modals, and recorders stay isolated.

use wasm_bindgen::JsCast;

use crate::chord::KeyChord;

/// Active focus context ordered strictly by isolation priority.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusContext {
    ModalDialog,
    Recording,
    Terminal,
    TextInput,
    Normal,
}

impl FocusContext {
    /// Detects the active focus context with strict priority:
    /// `ModalDialog > Recording > Terminal (before TEXTAREA) > TextInput > Normal`.
    pub fn detect() -> Self {
        let Some(doc) = web_sys::window().and_then(|window| window.document()) else {
            return Self::Normal;
        };
        if doc
            .query_selector("dialog[open], [role=dialog][aria-modal=true]")
            .ok()
            .flatten()
            .is_some()
        {
            return Self::ModalDialog;
        }
        if doc
            .query_selector("[data-keybinding-recorder=\"active\"]")
            .ok()
            .flatten()
            .is_some()
        {
            return Self::Recording;
        }
        let Some(active) = doc.active_element() else {
            return Self::Normal;
        };
        // Check terminal ancestry BEFORE TEXTAREA so hidden `#terminal-input-*` stays Terminal.
        if active
            .closest(".terminal-workspace")
            .ok()
            .flatten()
            .is_some()
        {
            return Self::Terminal;
        }
        let tag = active.tag_name().to_ascii_uppercase();
        let is_editable = active
            .dyn_ref::<web_sys::HtmlElement>()
            .is_some_and(web_sys::HtmlElement::is_content_editable);
        if matches!(tag.as_str(), "INPUT" | "TEXTAREA" | "SELECT") || is_editable {
            return Self::TextInput;
        }
        Self::Normal
    }

    /// Returns true when a global shortcut chord is allowed to fire in this focus context.
    pub fn is_allowed(self, chord: &KeyChord, is_meta: bool, is_terminal_safe: bool) -> bool {
        match self {
            Self::ModalDialog | Self::Recording => false,
            Self::Terminal => {
                is_meta || (is_terminal_safe && chord.primary && chord.shift && !chord.alt)
            }
            Self::TextInput => {
                if !chord.primary && chord.alt {
                    return false;
                }
                if chord.primary
                    && !chord.shift
                    && !chord.alt
                    && matches!(chord.key.as_str(), "c" | "v" | "x" | "a" | "z" | "y")
                {
                    return false;
                }
                true
            }
            Self::Normal => true,
        }
    }
}
