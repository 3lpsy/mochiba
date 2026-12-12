use serde::{Deserialize, Serialize};

use crate::validation::ValidationBuilder;
use crate::{ApprovalPolicy, EnsureValid, ValidationErrors};

pub const MAX_SPAWN_DEPTH_CEILING: u8 = 5;
pub const MAX_ACTIVE_CHILDREN_CEILING: u16 = 16;
pub const MAX_TOTAL_SPAWNS_CEILING: u16 = 64;
pub const MAX_CALLS_PER_MINUTE_CEILING: u16 = 300;
pub const MIN_TOOL_TOKEN_TTL_SECONDS: u64 = 60;
pub const MAX_TOOL_TOKEN_TTL_SECONDS: u64 = 3_600;
pub const MAX_ALLOWED_TARGETS: usize = 32;

const fn default_max_spawn_depth() -> u8 {
    1
}
const fn default_max_active_children() -> u16 {
    3
}
const fn default_max_total_spawns() -> u16 {
    10
}
const fn default_max_calls_per_minute() -> u16 {
    60
}
const fn default_tool_token_ttl() -> u64 {
    900
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentToolLimits {
    #[serde(default = "default_max_spawn_depth")]
    pub max_spawn_depth: u8,
    #[serde(default = "default_max_active_children")]
    pub max_active_children: u16,
    #[serde(default = "default_max_total_spawns")]
    pub max_total_spawns_per_session: u16,
    #[serde(default = "default_max_calls_per_minute")]
    pub max_calls_per_minute: u16,
    #[serde(default = "default_tool_token_ttl")]
    pub tool_token_ttl_seconds: u64,
}

impl Default for AgentToolLimits {
    fn default() -> Self {
        Self {
            max_spawn_depth: default_max_spawn_depth(),
            max_active_children: default_max_active_children(),
            max_total_spawns_per_session: default_max_total_spawns(),
            max_calls_per_minute: default_max_calls_per_minute(),
            tool_token_ttl_seconds: default_tool_token_ttl(),
        }
    }
}

impl AgentToolLimits {
    #[must_use]
    pub fn intersect(&self, other: &Self) -> Self {
        Self {
            max_spawn_depth: self.max_spawn_depth.min(other.max_spawn_depth),
            max_active_children: self.max_active_children.min(other.max_active_children),
            max_total_spawns_per_session: self
                .max_total_spawns_per_session
                .min(other.max_total_spawns_per_session),
            max_calls_per_minute: self.max_calls_per_minute.min(other.max_calls_per_minute),
            tool_token_ttl_seconds: self
                .tool_token_ttl_seconds
                .min(other.tool_token_ttl_seconds),
        }
    }

    pub fn is_narrower_or_equal(&self, ceiling: &Self) -> bool {
        self.max_spawn_depth <= ceiling.max_spawn_depth
            && self.max_active_children <= ceiling.max_active_children
            && self.max_total_spawns_per_session <= ceiling.max_total_spawns_per_session
            && self.max_calls_per_minute <= ceiling.max_calls_per_minute
            && self.tool_token_ttl_seconds <= ceiling.tool_token_ttl_seconds
    }
}

impl EnsureValid for AgentToolLimits {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut builder = ValidationBuilder::default();
        builder.require(
            self.max_spawn_depth <= MAX_SPAWN_DEPTH_CEILING,
            "max_spawn_depth",
            "out_of_range",
            "must be at most 5",
        );
        builder.require(
            self.max_active_children <= MAX_ACTIVE_CHILDREN_CEILING,
            "max_active_children",
            "out_of_range",
            "must be at most 16",
        );
        builder.require(
            self.max_total_spawns_per_session <= MAX_TOTAL_SPAWNS_CEILING,
            "max_total_spawns_per_session",
            "out_of_range",
            "must be at most 64",
        );
        builder.require(
            (1..=MAX_CALLS_PER_MINUTE_CEILING).contains(&self.max_calls_per_minute),
            "max_calls_per_minute",
            "out_of_range",
            "must be between 1 and 300",
        );
        builder.require(
            (MIN_TOOL_TOKEN_TTL_SECONDS..=MAX_TOOL_TOKEN_TTL_SECONDS)
                .contains(&self.tool_token_ttl_seconds),
            "tool_token_ttl_seconds",
            "out_of_range",
            "must be between 60 and 3600 seconds",
        );
        builder.finish()
    }
}

/// Strict permissiveness ordering: `Never` < `Untrusted` < `OnRequest` < `OnFailure` < `Auto` < `FullAccess`.
pub const fn approval_policy_rank(policy: ApprovalPolicy) -> u8 {
    match policy {
        ApprovalPolicy::Never => 0,
        ApprovalPolicy::Untrusted => 1,
        ApprovalPolicy::OnRequest => 2,
        ApprovalPolicy::OnFailure => 3,
        ApprovalPolicy::Auto => 4,
        ApprovalPolicy::FullAccess => 5,
    }
}

pub const fn strictest_approval_policy(a: ApprovalPolicy, b: ApprovalPolicy) -> ApprovalPolicy {
    if approval_policy_rank(a) <= approval_policy_rank(b) {
        a
    } else {
        b
    }
}

pub fn is_valid_template_segment(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
}
