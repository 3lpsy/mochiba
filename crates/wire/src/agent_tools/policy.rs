use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::limits::{
    AgentToolLimits, MAX_ALLOWED_TARGETS, is_valid_template_segment, strictest_approval_policy,
};
use super::overrides::SessionAgentToolOverride;
use crate::validation::ValidationBuilder;
use crate::{ApprovalPolicy, EnsureValid, ProfileId, SessionId, ValidationErrors};

/// Capabilities exposed 1:1 with the 7 `mochiba_*` MCP tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentToolKind {
    ListSessions,
    ReadSessionTranscript,
    ReadSessionFiles,
    SendSessionMessage,
    LaunchChildSession,
    LaunchJitOrchestrator,
    StopChildSession,
}

impl AgentToolKind {
    pub const ALL: [Self; 7] = [
        Self::ListSessions,
        Self::ReadSessionTranscript,
        Self::ReadSessionFiles,
        Self::SendSessionMessage,
        Self::LaunchChildSession,
        Self::LaunchJitOrchestrator,
        Self::StopChildSession,
    ];

    pub const fn mcp_name(self) -> &'static str {
        match self {
            Self::ListSessions => "mochiba_list_sessions",
            Self::ReadSessionTranscript => "mochiba_read_session",
            Self::ReadSessionFiles => "mochiba_read_session_files",
            Self::SendSessionMessage => "mochiba_send_session_message",
            Self::LaunchChildSession => "mochiba_launch_session",
            Self::LaunchJitOrchestrator => "mochiba_launch_orchestrator_session",
            Self::StopChildSession => "mochiba_stop_session",
        }
    }

    pub fn from_mcp_name(name: &str) -> Option<Self> {
        match name {
            "mochiba_list_sessions" => Some(Self::ListSessions),
            "mochiba_read_session" => Some(Self::ReadSessionTranscript),
            "mochiba_read_session_files" => Some(Self::ReadSessionFiles),
            "mochiba_send_session_message" => Some(Self::SendSessionMessage),
            "mochiba_launch_session" => Some(Self::LaunchChildSession),
            "mochiba_launch_orchestrator_session" => Some(Self::LaunchJitOrchestrator),
            "mochiba_stop_session" => Some(Self::StopChildSession),
            _ => None,
        }
    }
}

/// Ordered from strictest to broadest so `Ord::min` strictly narrows scope.
#[derive(
    Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum CrossSessionScope {
    #[default]
    None,
    ChildrenOnly,
    SameOwnerSameProfile,
    SameOwnerAnyProfile,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentToolPolicy {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub allowed_tools: BTreeSet<AgentToolKind>,
    #[serde(default)]
    pub cross_session_scope: CrossSessionScope,
    #[serde(default)]
    pub allow_explicit_grants: bool,
    #[serde(default)]
    pub allowed_session_ids: BTreeSet<SessionId>,
    #[serde(default)]
    pub allowed_target_profiles: BTreeSet<ProfileId>,
    #[serde(default)]
    pub allowed_worker_templates: BTreeSet<String>,
    #[serde(default)]
    pub max_child_approval_policy: Option<ApprovalPolicy>,
    #[serde(default)]
    pub limits: AgentToolLimits,
}

impl AgentToolPolicy {
    /// Computes the live narrowing intersection of this ceiling with a per-session override.
    #[must_use]
    pub fn intersect(&self, patch: &SessionAgentToolOverride) -> Self {
        Self {
            enabled: self.enabled && patch.enabled.unwrap_or(true),
            allowed_tools: match &patch.allowed_tools {
                Some(tools) => self.allowed_tools.intersection(tools).copied().collect(),
                None => self.allowed_tools.clone(),
            },
            cross_session_scope: patch
                .cross_session_scope
                .map_or(self.cross_session_scope, |s| {
                    self.cross_session_scope.min(s)
                }),
            allow_explicit_grants: self.allow_explicit_grants
                && patch.allow_explicit_grants.unwrap_or(true),
            allowed_session_ids: match &patch.allowed_session_ids {
                Some(ids) => self
                    .allowed_session_ids
                    .intersection(ids)
                    .copied()
                    .collect(),
                None => self.allowed_session_ids.clone(),
            },
            allowed_target_profiles: match &patch.allowed_target_profiles {
                Some(ids) => self
                    .allowed_target_profiles
                    .intersection(ids)
                    .copied()
                    .collect(),
                None => self.allowed_target_profiles.clone(),
            },
            allowed_worker_templates: match &patch.allowed_worker_templates {
                Some(templates) => self
                    .allowed_worker_templates
                    .intersection(templates)
                    .cloned()
                    .collect(),
                None => self.allowed_worker_templates.clone(),
            },
            max_child_approval_policy: match (
                self.max_child_approval_policy,
                patch.max_child_approval_policy,
            ) {
                (Some(a), Some(b)) => Some(strictest_approval_policy(a, b)),
                (Some(a), None) | (None, Some(a)) => Some(a),
                (None, None) => None,
            },
            limits: patch
                .limits
                .as_ref()
                .map_or(self.limits, |override_limits| {
                    self.limits.intersect(override_limits)
                }),
        }
    }
}

impl EnsureValid for AgentToolPolicy {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut builder = ValidationBuilder::default();
        validate_session_ids(&mut builder, &self.allowed_session_ids);
        validate_profile_ids(&mut builder, &self.allowed_target_profiles);
        validate_templates(&mut builder, &self.allowed_worker_templates);
        builder.merge(self.limits.ensure_valid(), "limits");
        builder.finish()
    }
}

pub(super) fn validate_session_ids(
    builder: &mut ValidationBuilder,
    sessions: &BTreeSet<SessionId>,
) {
    builder.require(
        sessions.len() <= MAX_ALLOWED_TARGETS,
        "allowed_session_ids",
        "too_many",
        "must have at most 32 session IDs",
    );
    for id in sessions {
        builder.merge(id.ensure_valid(), "allowed_session_ids");
    }
}

pub(super) fn validate_profile_ids(
    builder: &mut ValidationBuilder,
    profiles: &BTreeSet<ProfileId>,
) {
    builder.require(
        profiles.len() <= MAX_ALLOWED_TARGETS,
        "allowed_target_profiles",
        "too_many",
        "must have at most 32 profile IDs",
    );
    for id in profiles {
        builder.merge(id.ensure_valid(), "allowed_target_profiles");
    }
}

pub(super) fn validate_templates(builder: &mut ValidationBuilder, templates: &BTreeSet<String>) {
    builder.require(
        templates.len() <= MAX_ALLOWED_TARGETS,
        "allowed_worker_templates",
        "too_many",
        "must have at most 32 worker templates",
    );
    for template in templates {
        builder.require(
            is_valid_template_segment(template),
            "allowed_worker_templates",
            "invalid",
            "template identifiers must be 1 to 64 ASCII identifier characters",
        );
    }
}
