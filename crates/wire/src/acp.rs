use serde::{Deserialize, Serialize};

use crate::validation::ValidationBuilder;
use crate::{EnsureValid, ValidationErrors};

pub const MAX_ACP_AGENTS: usize = 32;
pub const MAX_ACP_AGENT_ID_BYTES: usize = 64;
pub const MAX_ACP_AGENT_LABEL_BYTES: usize = 128;

/// Returns whether an ACP agent ID is a valid lowercase ASCII slug (`[a-z0-9][a-z0-9_-]*`, 1..=64).
pub fn is_valid_acp_agent_id(value: &str) -> bool {
    let mut bytes = value.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    value.len() <= MAX_ACP_AGENT_ID_BYTES
        && (first.is_ascii_lowercase() || first.is_ascii_digit())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// Public ACP agent metadata advertised by an orchestrator over heartbeats (never host paths or args).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AcpAgentDescriptor {
    pub id: String,
    pub label: String,
}

impl EnsureValid for AcpAgentDescriptor {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = ValidationBuilder::default();
        validation.require(
            is_valid_acp_agent_id(&self.id),
            "id",
            "invalid",
            "must be a lowercase ASCII slug (1..=64 bytes)",
        );
        validation.text(&self.label, "label", MAX_ACP_AGENT_LABEL_BYTES);
        validation.require(
            !self.label.chars().any(char::is_control),
            "label",
            "invalid",
            "must not contain control characters",
        );
        validation.finish()
    }
}
