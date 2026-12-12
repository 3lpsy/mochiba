use std::collections::BTreeSet;
use std::path::Path;

use serde::Deserialize;
use serde_json::Value;

use crate::WireError;
use crate::validation::{MAX_ID_BYTES, ensure_text};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeResponse {
    pub codex_home: String,
    pub platform_family: String,
    pub platform_os: String,
    pub user_agent: String,
}

impl InitializeResponse {
    pub fn parse(value: Value) -> Result<Self, WireError> {
        let response: Self = serde_json::from_value(value)?;
        ensure_text(&response.codex_home, "codexHome", 4_096)?;
        if !Path::new(&response.codex_home).is_absolute() {
            return Err(WireError::invalid("codexHome", "must be an absolute path"));
        }
        ensure_text(&response.platform_family, "platformFamily", 128)?;
        ensure_text(&response.platform_os, "platformOs", 128)?;
        ensure_text(&response.user_agent, "userAgent", 1_024)?;
        Ok(response)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ModelListResponse {
    pub data: Vec<ModelDescriptor>,
    #[serde(default, rename = "nextCursor")]
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ModelDescriptor {
    pub model: String,
    #[serde(default, rename = "supportedReasoningEfforts")]
    pub supported_reasoning_efforts: Vec<ReasoningEffortOption>,
    #[serde(default, rename = "defaultReasoningEffort")]
    pub default_reasoning_effort: Option<String>,
    #[serde(default, rename = "isDefault")]
    pub is_default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ReasoningEffortOption {
    #[serde(rename = "reasoningEffort")]
    pub reasoning_effort: String,
}

impl ModelListResponse {
    pub fn parse(value: Value) -> Result<Self, WireError> {
        let response: Self = serde_json::from_value(value)?;
        if response.data.len() > 1_000 {
            return Err(WireError::invalid("data", "contains too many models"));
        }
        let mut seen = BTreeSet::new();
        for model in &response.data {
            ensure_text(&model.model, "data.model", 256)?;
            if model.supported_reasoning_efforts.len() > 32 {
                return Err(WireError::invalid(
                    "supportedReasoningEfforts",
                    "too many efforts",
                ));
            }
            for effort in &model.supported_reasoning_efforts {
                ensure_text(&effort.reasoning_effort, "reasoningEffort", 64)?;
            }
            if let Some(effort) = &model.default_reasoning_effort {
                ensure_text(effort, "defaultReasoningEffort", 64)?;
            }
            if !seen.insert(&model.model) {
                return Err(WireError::invalid("data.model", "must be unique"));
            }
        }
        if let Some(cursor) = &response.next_cursor {
            ensure_text(cursor, "nextCursor", MAX_ID_BYTES)?;
        }
        Ok(response)
    }

    pub fn models(&self) -> Vec<String> {
        self.data.iter().map(|model| model.model.clone()).collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ThreadResponse {
    pub thread: Thread,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Thread {
    pub id: String,
}

impl ThreadResponse {
    pub fn parse(value: Value) -> Result<Self, WireError> {
        let response: Self = serde_json::from_value(value)?;
        ensure_text(&response.thread.id, "thread.id", MAX_ID_BYTES)?;
        Ok(response)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TurnResponse {
    pub turn: Turn,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Turn {
    pub id: String,
}

impl TurnResponse {
    pub fn parse(value: Value) -> Result<Self, WireError> {
        let response: Self = serde_json::from_value(value)?;
        ensure_text(&response.turn.id, "turn.id", MAX_ID_BYTES)?;
        Ok(response)
    }
}
