use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::agent_tools::{
    AgentToolPolicy, MAX_SPAWN_DEPTH_CEILING, MAX_TOTAL_SPAWNS_CEILING, SessionAgentToolOverride,
    is_valid_template_segment,
};
use crate::validation::ValidationBuilder;
use crate::{EnsureValid, HarnessKind, ProfileId, SessionId, ValidationErrors};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSpawnLineage {
    pub session_id: SessionId,
    #[serde(default)]
    pub parent_session_id: Option<SessionId>,
    pub root_session_id: SessionId,
    #[serde(default)]
    pub spawn_depth: u8,
    #[serde(default)]
    pub inherited_max_spawn_depth: u8,
    #[serde(default)]
    pub total_spawns: u16,
    #[serde(default)]
    pub child_session_ids: Vec<SessionId>,
    #[serde(default)]
    pub worker_lease_id: Option<Uuid>,
    #[serde(default)]
    pub template_id: Option<String>,
}

impl SessionSpawnLineage {
    pub fn root(session_id: SessionId, max_spawn_depth: u8) -> Self {
        Self {
            session_id,
            parent_session_id: None,
            root_session_id: session_id,
            spawn_depth: 0,
            inherited_max_spawn_depth: max_spawn_depth.min(MAX_SPAWN_DEPTH_CEILING),
            total_spawns: 0,
            child_session_ids: Vec::new(),
            worker_lease_id: None,
            template_id: None,
        }
    }
}

impl EnsureValid for SessionSpawnLineage {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut builder = ValidationBuilder::default();
        builder.merge(self.session_id.ensure_valid(), "session_id");
        builder.merge(self.root_session_id.ensure_valid(), "root_session_id");
        if let Some(parent) = self.parent_session_id {
            builder.merge(parent.ensure_valid(), "parent_session_id");
            builder.require(
                parent != self.session_id,
                "parent_session_id",
                "invalid",
                "session cannot be its own parent",
            );
        }
        builder.require(
            self.spawn_depth <= MAX_SPAWN_DEPTH_CEILING,
            "spawn_depth",
            "out_of_range",
            "must be at most 5",
        );
        builder.require(
            self.inherited_max_spawn_depth <= MAX_SPAWN_DEPTH_CEILING,
            "inherited_max_spawn_depth",
            "out_of_range",
            "must be at most 5",
        );
        builder.require(
            self.total_spawns <= MAX_TOTAL_SPAWNS_CEILING,
            "total_spawns",
            "out_of_range",
            "must be at most 64",
        );
        builder.require(
            self.child_session_ids.len() <= usize::from(MAX_TOTAL_SPAWNS_CEILING),
            "child_session_ids",
            "too_many",
            "must have at most 64 child sessions",
        );
        for child in &self.child_session_ids {
            builder.merge(child.ensure_valid(), "child_session_ids");
        }
        if let Some(template) = &self.template_id {
            builder.require(
                is_valid_template_segment(template),
                "template_id",
                "invalid",
                "must be a valid template identifier",
            );
        }
        builder.finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSpawnedChildView {
    pub session_id: SessionId,
    pub harness: HarnessKind,
    pub profile_id: ProfileId,
    pub machine_id: String,
    pub status: String,
    pub spawn_depth: u8,
    #[serde(default)]
    pub worker_lease_id: Option<Uuid>,
    #[serde(default)]
    pub template_id: Option<String>,
    #[serde(default)]
    pub backend: Option<String>,
    #[serde(default)]
    pub lease_state: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionAgentToolsView {
    pub session_id: SessionId,
    pub profile_policy: AgentToolPolicy,
    #[serde(default)]
    pub session_override: Option<SessionAgentToolOverride>,
    pub effective_policy: AgentToolPolicy,
    pub lineage: SessionSpawnLineage,
    pub active_children: u16,
}
