use crate::SessionId;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationEvent {
    Approval,
    InputRequested,
    TurnCompleted,
    TurnFailed,
}

impl NotificationEvent {
    pub const ALL: [Self; 4] = [
        Self::Approval,
        Self::InputRequested,
        Self::TurnCompleted,
        Self::TurnFailed,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Approval => "Approval needed",
            Self::InputRequested => "Input requested",
            Self::TurnCompleted => "Turn completed",
            Self::TurnFailed => "Turn failed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NotificationRule {
    pub destination: String,
    pub events: BTreeSet<NotificationEvent>,
    pub request: NotificationRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum NotificationRequest {
    Http {
        method: NotificationMethod,
        content_type: String,
        #[serde(default)]
        headers: BTreeMap<String, String>,
        body: String,
    },
    Ntfy,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum NotificationMethod {
    Post,
    Put,
    Patch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionNotification {
    pub event: NotificationEvent,
    pub session_id: SessionId,
    pub sequence: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationSettings {
    pub revision: Option<u64>,
    pub destinations: Vec<String>,
    pub rules: Vec<NotificationRule>,
}
