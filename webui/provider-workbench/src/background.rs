//! Workbench-owned background thread launch queue and cross-component voice command triggers.

use dioxus::dioxus_core::current_scope_id;
use dioxus::prelude::*;
use gatehouse_wire::{RequestId, SessionId};

/// Status of an asynchronous background session launch initiated from the new-session composer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackgroundLaunchStatus {
    Launching,
    Ready(SessionId),
    Failed {
        session_id: Option<SessionId>,
        message: String,
    },
}

/// One tracked background thread submission rendered in the workbench status strip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackgroundLaunch {
    pub id: RequestId,
    pub preview: String,
    pub status: BackgroundLaunchStatus,
}

/// Lifecycle-safe background launch state owned by `Workbench` so tasks survive composer unmounts.
#[derive(Clone, Copy, PartialEq)]
pub struct BackgroundLaunches {
    pub scope: ScopeId,
    pub items: Signal<Vec<BackgroundLaunch>>,
    pub is_background_mode: Signal<bool>,
}

impl BackgroundLaunches {
    pub fn new() -> Self {
        Self {
            scope: current_scope_id(),
            items: Signal::new(Vec::new()),
            is_background_mode: Signal::new(false),
        }
    }

    pub fn push(mut self, id: RequestId, preview: String) {
        self.items.write().push(BackgroundLaunch {
            id,
            preview,
            status: BackgroundLaunchStatus::Launching,
        });
    }

    pub fn mark_ready(mut self, id: RequestId, session_id: SessionId) {
        if let Some(item) = self.items.write().iter_mut().find(|item| item.id == id) {
            item.status = BackgroundLaunchStatus::Ready(session_id);
        }
    }

    pub fn mark_failed(mut self, id: RequestId, session_id: Option<SessionId>, message: String) {
        if let Some(item) = self.items.write().iter_mut().find(|item| item.id == id) {
            item.status = BackgroundLaunchStatus::Failed {
                session_id,
                message,
            };
        }
    }

    pub fn dismiss(mut self, id: RequestId) {
        self.items.write().retain(|item| item.id != id);
    }

    /// Builds a compact one-line preview label for a background prompt.
    pub fn preview_snippet(text: &str, attachment_count: usize) -> String {
        let first_line = text
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("");
        if first_line.is_empty() {
            return if attachment_count == 1 {
                "1 attachment".into()
            } else {
                format!("{attachment_count} attachments")
            };
        }
        let mut snippet: String = first_line.chars().take(60).collect();
        if first_line.chars().count() > 60 {
            snippet.push('…');
        }
        snippet
    }
}

impl Default for BackgroundLaunches {
    fn default() -> Self {
        Self::new()
    }
}

/// Monotonic command-palette / keybinding trigger signals consumed by voice controls.
#[derive(Clone, Copy, PartialEq)]
pub struct VoiceTriggers {
    pub dictation_nonce: Signal<u64>,
    pub conversation_nonce: Signal<u64>,
}

impl VoiceTriggers {
    pub fn new() -> Self {
        Self {
            dictation_nonce: Signal::new(0),
            conversation_nonce: Signal::new(0),
        }
    }

    pub fn trigger_dictation(mut self) {
        self.dictation_nonce += 1;
    }

    pub fn trigger_conversation(mut self) {
        self.conversation_nonce += 1;
    }
}

impl Default for VoiceTriggers {
    fn default() -> Self {
        Self::new()
    }
}
