use serde::{Deserialize, Serialize};

use crate::agent_tools::{AgentToolKind, is_valid_template_segment};
use crate::validation::ValidationBuilder;
use crate::{ActorId, EnsureValid, SessionId, ValidationErrors};

pub const MAX_AGENT_TOOL_AUDIT_CODE: usize = 64;
pub const MAX_AGENT_TOOL_AUDIT_PATH: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum AgentToolAuditOutcome {
    Allowed,
    Denied { code: String },
    Failed { code: String },
}

/// Metadata-only invocation record; never stores prompts, transcripts, file contents, or secrets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentToolAuditRecord {
    pub id: String,
    pub recorded_at_unix_seconds: u64,
    pub session_id: SessionId,
    pub actor_id: ActorId,
    pub tool: AgentToolKind,
    #[serde(default)]
    pub target_session_id: Option<SessionId>,
    #[serde(default)]
    pub target_template_id: Option<String>,
    #[serde(default)]
    pub target_path: Option<String>,
    pub outcome: AgentToolAuditOutcome,
    pub latency_ms: u64,
}

impl EnsureValid for AgentToolAuditRecord {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut builder = ValidationBuilder::default();
        builder.text(&self.id, "id", 128);
        builder.merge(self.session_id.ensure_valid(), "session_id");
        builder.merge(self.actor_id.ensure_valid(), "actor_id");
        if let Some(target) = self.target_session_id {
            builder.merge(target.ensure_valid(), "target_session_id");
        }
        if let Some(template) = &self.target_template_id {
            builder.require(
                is_valid_template_segment(template),
                "target_template_id",
                "invalid",
                "template identifiers must be 1 to 64 ASCII identifier characters",
            );
        }
        if let Some(path) = &self.target_path {
            builder.bounded_text(path, "target_path", MAX_AGENT_TOOL_AUDIT_PATH);
        }
        if let AgentToolAuditOutcome::Denied { code } | AgentToolAuditOutcome::Failed { code } =
            &self.outcome
        {
            builder.text(code, "outcome.code", MAX_AGENT_TOOL_AUDIT_CODE);
        }
        builder.finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentToolAuditPage {
    pub items: Vec<AgentToolAuditRecord>,
    pub next: Option<String>,
}
