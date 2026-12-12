use std::collections::BTreeSet;

use gatehouse_wire::{
    AgentToolAuditOutcome, AgentToolKind, AgentToolPolicy, ApprovalPolicy, CrossSessionPermission,
    CrossSessionScope, SessionAgentToolOverride, SessionId,
};

pub(super) const STYLE: &str = include_str!("style.css");

pub(super) fn short_session_id(id: SessionId) -> String {
    let raw = id.to_string();
    raw.get(..8).unwrap_or(&raw).to_owned()
}

pub(super) fn tool_short_label(kind: AgentToolKind) -> &'static str {
    match kind {
        AgentToolKind::ListSessions => "List sessions",
        AgentToolKind::ReadSessionTranscript => "Read transcript",
        AgentToolKind::ReadSessionFiles => "Read files",
        AgentToolKind::SendSessionMessage => "Send message",
        AgentToolKind::LaunchChildSession => "Launch child",
        AgentToolKind::LaunchJitOrchestrator => "Launch JIT orchestrator",
        AgentToolKind::StopChildSession => "Stop child",
    }
}

pub(super) fn scope_label(scope: CrossSessionScope) -> &'static str {
    match scope {
        CrossSessionScope::None => "None",
        CrossSessionScope::ChildrenOnly => "Children only",
        CrossSessionScope::SameOwnerSameProfile => "Same owner, same profile",
        CrossSessionScope::SameOwnerAnyProfile => "Same owner, any profile",
    }
}

pub(super) fn permission_label(permission: CrossSessionPermission) -> &'static str {
    match permission {
        CrossSessionPermission::ReadTranscript => "Transcript",
        CrossSessionPermission::ReadFiles => "Files",
        CrossSessionPermission::SendMessage => "Message",
    }
}

pub(super) fn approval_label(policy: Option<ApprovalPolicy>) -> &'static str {
    match policy {
        None => "Parent ceiling",
        Some(ApprovalPolicy::Never) => "Deny unapproved",
        Some(ApprovalPolicy::Untrusted) => "Untrusted",
        Some(ApprovalPolicy::OnRequest) => "On request",
        Some(ApprovalPolicy::OnFailure) => "On failure",
        Some(ApprovalPolicy::Auto) => "Auto",
        Some(ApprovalPolicy::FullAccess) => "Full Access",
    }
}

pub(super) fn audit_outcome_label(outcome: &AgentToolAuditOutcome) -> String {
    match outcome {
        AgentToolAuditOutcome::Allowed => "Allowed".to_owned(),
        AgentToolAuditOutcome::Denied { code } => format!("Denied ({code})"),
        AgentToolAuditOutcome::Failed { code } => format!("Failed ({code})"),
    }
}

pub(super) fn is_denied_or_failed(outcome: &AgentToolAuditOutcome) -> bool {
    !matches!(outcome, AgentToolAuditOutcome::Allowed)
}

pub(super) fn is_terminal_child_status(status: &str) -> bool {
    matches!(status, "stopped" | "completed" | "failed" | "ended")
}

/// Updates narrowing override fields while preserving unrelated restrictions on `existing`.
pub(super) fn build_narrowing_override(
    ceiling: &AgentToolPolicy,
    existing: Option<&SessionAgentToolOverride>,
    enabled: bool,
    allowed_tools: &BTreeSet<AgentToolKind>,
    allow_explicit_grants: bool,
) -> SessionAgentToolOverride {
    let tools = ceiling
        .allowed_tools
        .intersection(allowed_tools)
        .copied()
        .collect::<BTreeSet<_>>();
    let mut patch = existing.cloned().unwrap_or_default();
    patch.enabled = (!enabled).then_some(false);
    patch.allowed_tools = (tools != ceiling.allowed_tools).then_some(tools);
    patch.allow_explicit_grants =
        (ceiling.allow_explicit_grants && !allow_explicit_grants).then_some(false);
    patch
}

/// Parses optional grant TTL in minutes (`1..=10080`), rejecting malformed or out-of-range values.
pub(super) fn parse_grant_ttl_seconds(raw: &str) -> Result<Option<u64>, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let minutes = trimmed
        .parse::<u64>()
        .map_err(|_| "Expiry must be a whole number of minutes (1 to 10080) or blank.")?;
    if !(1..=10_080).contains(&minutes) {
        return Err("Expiry must be between 1 and 10080 minutes (or blank for session lifetime).");
    }
    Ok(Some(minutes.saturating_mul(60)))
}

pub(super) fn format_unix_time(unix_seconds: u64) -> String {
    let secs_of_day = unix_seconds % 86_400;
    let hours = secs_of_day / 3_600;
    let minutes = (secs_of_day % 3_600) / 60;
    let seconds = secs_of_day % 60;
    format!("{hours:02}:{minutes:02}:{seconds:02}Z")
}
