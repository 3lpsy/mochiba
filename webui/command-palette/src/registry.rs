//! Typed command registry covering all 20 workbench commands with ranked search.

use gatehouse_wire::SessionId;
use serde::{Deserialize, Serialize};

use crate::chord::KeyChord;
use crate::specs::SPECS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CommandCategory {
    Navigation,
    Workspace,
    Terminal,
    Voice,
    Session,
}

impl CommandCategory {
    pub const ALL: [Self; 5] = [
        Self::Navigation,
        Self::Workspace,
        Self::Terminal,
        Self::Voice,
        Self::Session,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Navigation => "Navigation",
            Self::Workspace => "Workspace",
            Self::Terminal => "Terminal",
            Self::Voice => "Voice",
            Self::Session => "Session",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandId {
    OpenPalette,
    NewSession,
    OpenSettings,
    OpenKeybindings,
    ToggleSidebar,
    ToggleRightPanel,
    ToggleTerminal,
    TabFiles,
    TabChanges,
    TabUsage,
    TabTools,
    TabIde,
    TabNetwork,
    OpenDiff,
    FocusComposer,
    FocusTerminal,
    ToggleVoiceConversation,
    ToggleDictation,
    ApprovePendingRequest,
    ToggleBackgroundSubmit,
}

/// Action emitted by the command palette or a global keybinding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Command(CommandId),
    SettingsPage(&'static str),
    Notifications,
    Session(SessionId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandSpec {
    pub id: CommandId,
    pub label: &'static str,
    pub keywords: &'static [&'static str],
    pub category: CommandCategory,
    pub default_chord: Option<KeyChord>,
    pub is_terminal_safe: bool,
}

pub struct CommandRegistry;

impl CommandRegistry {
    /// Returns all 20 registered workbench commands in display order.
    pub fn all() -> Vec<CommandSpec> {
        SPECS
            .iter()
            .map(
                |&(id, label, keywords, category, chord, is_terminal_safe)| CommandSpec {
                    id,
                    label,
                    keywords,
                    category,
                    default_chord: chord.map(|(key, shift)| KeyChord::primary(key, shift)),
                    is_terminal_safe,
                },
            )
            .collect()
    }

    pub fn find(id: CommandId) -> CommandSpec {
        Self::all()
            .into_iter()
            .find(|spec| spec.id == id)
            .expect("registered command id")
    }

    /// Searches commands with prefix and keyword ranking.
    pub fn search(query: &str) -> Vec<CommandSpec> {
        let q = query.trim().to_ascii_lowercase();
        let all = Self::all();
        if q.is_empty() {
            return all;
        }
        let mut scored: Vec<(u8, usize, CommandSpec)> = all
            .into_iter()
            .enumerate()
            .filter_map(|(idx, item)| {
                let label = item.label.to_ascii_lowercase();
                let score = if label == q {
                    0
                } else if label.starts_with(&q) {
                    1
                } else if label.contains(&q) {
                    2
                } else if item
                    .keywords
                    .iter()
                    .any(|kw| kw.to_ascii_lowercase().starts_with(&q))
                {
                    3
                } else if item
                    .keywords
                    .iter()
                    .any(|kw| kw.to_ascii_lowercase().contains(&q))
                {
                    4
                } else if item.category.label().to_ascii_lowercase().contains(&q) {
                    5
                } else {
                    return None;
                };
                Some((score, idx, item))
            })
            .collect();
        scored.sort_by_key(|(score, idx, _)| (*score, *idx));
        scored.into_iter().map(|(_, _, item)| item).collect()
    }
}
