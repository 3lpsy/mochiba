//! Opt-in 500 ms debounced autosave preferences, save state machine, and editor thresholds.

use gatehouse_wire::ActorId;

pub(super) const AUTOSAVE_DEBOUNCE_MS: u32 = 500;
pub(super) const MAX_HIGHLIGHT_BYTES: usize = 262_144;
pub(super) const MAX_HIGHLIGHT_LINES: usize = 5_000;

/// Lifecycle state of manual and debounced autosave writes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) enum SaveState {
    #[default]
    Idle,
    Pending,
    Saving,
    Saved,
    Conflict(String),
    Error(String),
}

impl SaveState {
    pub(super) fn is_conflict(&self) -> bool {
        matches!(self, Self::Conflict(_))
    }

    pub(super) fn status_label(&self) -> Option<&'static str> {
        match self {
            Self::Pending => Some("Autosave queued"),
            Self::Saving => Some("Saving…"),
            Self::Saved => Some("Saved"),
            Self::Conflict(_) => Some("Conflict"),
            Self::Idle | Self::Error(_) => None,
        }
    }
}

/// Counts lines using `split('\n')` so trailing newlines match `<textarea>` row parity 1:1.
pub(super) fn line_count(text: &str) -> usize {
    text.split('\n').count()
}

/// Returns true when syntax highlighting the backdrop stays within interactive DOM budgets.
pub(super) fn should_highlight_backdrop(text: &str) -> bool {
    text.len() <= MAX_HIGHLIGHT_BYTES && line_count(text) <= MAX_HIGHLIGHT_LINES
}

/// Snapshot evaluated when a 500 ms autosave debounce timer fires.
pub(super) struct AutosaveCheck<'a> {
    pub can_autosave: bool,
    pub is_busy: bool,
    pub is_dirty: bool,
    pub state: &'a SaveState,
    pub current_generation: u64,
    pub scheduled_generation: u64,
}

/// Returns true when a debounced autosave timer should dispatch a write.
pub(super) fn should_trigger_autosave(check: &AutosaveCheck<'_>) -> bool {
    check.can_autosave
        && !check.is_busy
        && check.is_dirty
        && matches!(check.state, SaveState::Pending)
        && check.current_generation == check.scheduled_generation
}

/// Returns true when edits typed mid-flight require a fresh debounce cycle after save completes.
pub(super) fn should_reschedule_after_save(
    enabled: bool,
    can_edit: bool,
    current_draft: &str,
    saved_snapshot: &str,
    state: &SaveState,
) -> bool {
    enabled && can_edit && current_draft != saved_snapshot && !state.is_conflict()
}

fn storage_key(actor: ActorId) -> String {
    format!("mochiba.editor.autosave.{actor}")
}

/// Loads the per-actor opt-in autosave preference (defaults to `false`).
pub(super) fn load_autosave_enabled(actor: ActorId) -> bool {
    web_sys::window()
        .and_then(|window| window.local_storage().ok().flatten())
        .and_then(|storage| storage.get_item(&storage_key(actor)).ok().flatten())
        .is_some_and(|raw| raw == "true")
}

/// Persists the per-actor opt-in autosave preference.
pub(super) fn save_autosave_enabled(actor: ActorId, enabled: bool) {
    if let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
        let _ = storage.set_item(&storage_key(actor), if enabled { "true" } else { "false" });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_count_preserves_trailing_empty_line_parity() {
        assert_eq!(line_count(""), 1);
        assert_eq!(line_count("a"), 1);
        assert_eq!(line_count("a\n"), 2);
        assert_eq!(line_count("a\nb\n"), 3);
    }

    #[test]
    fn autosave_debounce_gating_respects_generation_and_conflict_pause() {
        assert!(should_trigger_autosave(&AutosaveCheck {
            can_autosave: true,
            is_busy: false,
            is_dirty: true,
            state: &SaveState::Pending,
            current_generation: 5,
            scheduled_generation: 5,
        }));
        // Stale debounce timer must not fire after a newer keystroke.
        assert!(!should_trigger_autosave(&AutosaveCheck {
            can_autosave: true,
            is_busy: false,
            is_dirty: true,
            state: &SaveState::Pending,
            current_generation: 6,
            scheduled_generation: 5,
        }));
        // Optimistic conflict immediately pauses autosave until reloaded.
        assert!(!should_trigger_autosave(&AutosaveCheck {
            can_autosave: true,
            is_busy: false,
            is_dirty: true,
            state: &SaveState::Conflict("changed".into()),
            current_generation: 6,
            scheduled_generation: 6,
        }));
        // Non-conflict errors and Idle (e.g. dismissed conflict) pause autosave until a new edit.
        for paused_state in [
            SaveState::Idle,
            SaveState::Saving,
            SaveState::Saved,
            SaveState::Error("network error".into()),
        ] {
            assert!(
                !should_trigger_autosave(&AutosaveCheck {
                    can_autosave: true,
                    is_busy: false,
                    is_dirty: true,
                    state: &paused_state,
                    current_generation: 7,
                    scheduled_generation: 7,
                }),
                "autosave must not trigger in state {paused_state:?}"
            );
        }
    }

    #[test]
    fn mid_flight_edit_reschedules_save_after_completion() {
        assert!(should_reschedule_after_save(
            true,
            true,
            "v1 + mid-flight edit",
            "v1",
            &SaveState::Saved
        ));
        assert!(!should_reschedule_after_save(
            true,
            true,
            "v1",
            "v1",
            &SaveState::Saved
        ));
        assert!(!should_reschedule_after_save(
            true,
            true,
            "v1 + edit",
            "v1",
            &SaveState::Conflict("conflict".into())
        ));
    }

    #[test]
    fn highlight_backdrop_respects_size_and_line_caps() {
        assert!(should_highlight_backdrop("fn main() {}\n"));
        let too_large = "x".repeat(MAX_HIGHLIGHT_BYTES + 1);
        assert!(!should_highlight_backdrop(&too_large));
        let too_many_lines = "\n".repeat(MAX_HIGHLIGHT_LINES);
        assert!(!should_highlight_backdrop(&too_many_lines));
    }
}
