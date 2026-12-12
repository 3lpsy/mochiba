use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::validation::ValidationBuilder;
use crate::{ApprovalPolicy, EnsureValid, ProfileId, RequestId, SessionId, ValidationErrors};

use super::limits::{AgentToolLimits, approval_policy_rank};
use super::policy::{
    AgentToolKind, AgentToolPolicy, CrossSessionScope, validate_profile_ids, validate_session_ids,
    validate_templates,
};

/// Optional per-session narrowing patch; every field may only restrict the profile ceiling.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionAgentToolOverride {
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub allowed_tools: Option<BTreeSet<AgentToolKind>>,
    #[serde(default)]
    pub cross_session_scope: Option<CrossSessionScope>,
    #[serde(default)]
    pub allow_explicit_grants: Option<bool>,
    #[serde(default)]
    pub allowed_session_ids: Option<BTreeSet<SessionId>>,
    #[serde(default)]
    pub allowed_target_profiles: Option<BTreeSet<ProfileId>>,
    #[serde(default)]
    pub allowed_worker_templates: Option<BTreeSet<String>>,
    #[serde(default)]
    pub max_child_approval_policy: Option<ApprovalPolicy>,
    #[serde(default)]
    pub limits: Option<AgentToolLimits>,
}

impl SessionAgentToolOverride {
    /// Returns true only when every specified field is at or below `ceiling`.
    pub fn is_narrowing(&self, ceiling: &AgentToolPolicy) -> bool {
        if self.enabled == Some(true) && !ceiling.enabled {
            return false;
        }
        if let Some(tools) = &self.allowed_tools
            && !tools.is_subset(&ceiling.allowed_tools)
        {
            return false;
        }
        if let Some(scope) = self.cross_session_scope
            && scope > ceiling.cross_session_scope
        {
            return false;
        }
        if self.allow_explicit_grants == Some(true) && !ceiling.allow_explicit_grants {
            return false;
        }
        if let Some(ids) = &self.allowed_session_ids
            && !ids.is_subset(&ceiling.allowed_session_ids)
        {
            return false;
        }
        if let Some(profiles) = &self.allowed_target_profiles
            && !profiles.is_subset(&ceiling.allowed_target_profiles)
        {
            return false;
        }
        if let Some(templates) = &self.allowed_worker_templates
            && !templates.is_subset(&ceiling.allowed_worker_templates)
        {
            return false;
        }
        if let (Some(requested), Some(max)) = (
            self.max_child_approval_policy,
            ceiling.max_child_approval_policy,
        ) && approval_policy_rank(requested) > approval_policy_rank(max)
        {
            return false;
        }
        if let Some(limits) = &self.limits
            && !limits.is_narrower_or_equal(&ceiling.limits)
        {
            return false;
        }
        true
    }
}

impl EnsureValid for SessionAgentToolOverride {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut builder = ValidationBuilder::default();
        if let Some(ids) = &self.allowed_session_ids {
            validate_session_ids(&mut builder, ids);
        }
        if let Some(profiles) = &self.allowed_target_profiles {
            validate_profile_ids(&mut builder, profiles);
        }
        if let Some(templates) = &self.allowed_worker_templates {
            validate_templates(&mut builder, templates);
        }
        if let Some(limits) = &self.limits {
            builder.merge(limits.ensure_valid(), "limits");
        }
        builder.finish()
    }
}

/// Server-emitted launch grant attached solely to `ServerMessage::Start`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentToolsLaunchGrant {
    pub enabled: bool,
    #[serde(default)]
    pub allowed_tools: BTreeSet<AgentToolKind>,
    pub token_grant_id: RequestId,
    pub expires_at_unix_seconds: u64,
}

impl EnsureValid for AgentToolsLaunchGrant {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut builder = ValidationBuilder::default();
        builder.merge(self.token_grant_id.ensure_valid(), "token_grant_id");
        builder.require(
            self.expires_at_unix_seconds > 0,
            "expires_at_unix_seconds",
            "required",
            "must be greater than zero",
        );
        builder.finish()
    }
}
