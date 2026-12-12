use crate::SessionId;
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadSection {
    Pinned,
    #[default]
    Active,
    Settled,
    Snoozed,
}

impl ThreadSection {
    pub const ALL: [Self; 4] = [Self::Pinned, Self::Active, Self::Settled, Self::Snoozed];
    pub fn label(self) -> &'static str {
        match self {
            Self::Pinned => "Pinned",
            Self::Active => "Active",
            Self::Settled => "Settled",
            Self::Snoozed => "Snoozed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadSearchHit {
    pub cursor: String,
    pub session_id: SessionId,
    pub source: String,
    pub snippet: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadSearchPage {
    pub hits: Vec<ThreadSearchHit>,
    pub next: Option<String>,
}
