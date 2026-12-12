use gatehouse_wire::{
    AgentToolKind, AgentToolPolicy, ApprovalPolicy, CrossSessionPermission, CrossSessionScope,
};

pub(crate) fn tool_label(kind: AgentToolKind) -> &'static str {
    match kind {
        AgentToolKind::ListSessions => "List authorized sessions",
        AgentToolKind::ReadSessionTranscript => "Read session transcript",
        AgentToolKind::ReadSessionFiles => "Read session files (read-only)",
        AgentToolKind::SendSessionMessage => "Send session message",
        AgentToolKind::LaunchChildSession => "Launch child session",
        AgentToolKind::LaunchJitOrchestrator => "Launch JIT orchestrator session",
        AgentToolKind::StopChildSession => "Stop spawned child session",
    }
}

pub(crate) fn scope_label(scope: CrossSessionScope) -> &'static str {
    match scope {
        CrossSessionScope::None => "None",
        CrossSessionScope::ChildrenOnly => "Children only",
        CrossSessionScope::SameOwnerSameProfile => "Same owner, same profile",
        CrossSessionScope::SameOwnerAnyProfile => "Same owner, any allowed profile",
    }
}

pub(crate) fn scope_value(scope: CrossSessionScope) -> &'static str {
    match scope {
        CrossSessionScope::None => "none",
        CrossSessionScope::ChildrenOnly => "children_only",
        CrossSessionScope::SameOwnerSameProfile => "same_owner_same_profile",
        CrossSessionScope::SameOwnerAnyProfile => "same_owner_any_profile",
    }
}

pub(crate) fn parse_scope(value: &str) -> CrossSessionScope {
    match value {
        "children_only" => CrossSessionScope::ChildrenOnly,
        "same_owner_same_profile" => CrossSessionScope::SameOwnerSameProfile,
        "same_owner_any_profile" => CrossSessionScope::SameOwnerAnyProfile,
        _ => CrossSessionScope::None,
    }
}

pub(crate) fn approval_ceiling_value(policy: Option<ApprovalPolicy>) -> &'static str {
    match policy {
        None => "",
        Some(ApprovalPolicy::Never) => "never",
        Some(ApprovalPolicy::Untrusted) => "untrusted",
        Some(ApprovalPolicy::OnRequest) => "on_request",
        Some(ApprovalPolicy::OnFailure) => "on_failure",
        Some(ApprovalPolicy::Auto) => "auto",
        Some(ApprovalPolicy::FullAccess) => "full_access",
    }
}

pub(crate) fn parse_approval_ceiling(value: &str) -> Option<ApprovalPolicy> {
    match value {
        "never" => Some(ApprovalPolicy::Never),
        "untrusted" => Some(ApprovalPolicy::Untrusted),
        "on_request" => Some(ApprovalPolicy::OnRequest),
        "on_failure" => Some(ApprovalPolicy::OnFailure),
        "auto" => Some(ApprovalPolicy::Auto),
        "full_access" => Some(ApprovalPolicy::FullAccess),
        _ => None,
    }
}

pub(crate) fn approval_ceiling_label(policy: Option<ApprovalPolicy>) -> &'static str {
    match policy {
        None => "Inherit parent ceiling",
        Some(ApprovalPolicy::Never) => "Deny unapproved actions",
        Some(ApprovalPolicy::Untrusted) => "Untrusted",
        Some(ApprovalPolicy::OnRequest) => "On request",
        Some(ApprovalPolicy::OnFailure) => "On failure",
        Some(ApprovalPolicy::Auto) => "Auto",
        Some(ApprovalPolicy::FullAccess) => "Full Access",
    }
}

pub(crate) fn permission_label(permission: CrossSessionPermission) -> &'static str {
    match permission {
        CrossSessionPermission::ReadTranscript => "Transcript",
        CrossSessionPermission::ReadFiles => "Files",
        CrossSessionPermission::SendMessage => "Message",
    }
}

/// Builds concise `dl.record-details` rows summarizing a profile's agent-tool ceiling.
pub(crate) fn profile_summary_rows(policy: &AgentToolPolicy) -> Vec<(&'static str, String)> {
    if !policy.enabled {
        return vec![("Agent tools", "Disabled".to_owned())];
    }
    let tools = if policy.allowed_tools.is_empty() {
        "Enabled (0 tools)".to_owned()
    } else {
        let names = policy
            .allowed_tools
            .iter()
            .map(|tool| tool.mcp_name())
            .collect::<Vec<_>>()
            .join(", ");
        format!("Enabled ({} tools): {names}", policy.allowed_tools.len())
    };
    let scope = format!(
        "{} · {}",
        scope_label(policy.cross_session_scope),
        if policy.allow_explicit_grants {
            "live grants allowed"
        } else {
            "live grants disabled"
        }
    );
    let targets = format!(
        "{} target profile(s) · {} JIT template(s)",
        policy.allowed_target_profiles.len(),
        policy.allowed_worker_templates.len()
    );
    let limits = format!(
        "Depth {} · Active children {} · Total spawns {} · {}/min · {}s token TTL",
        policy.limits.max_spawn_depth,
        policy.limits.max_active_children,
        policy.limits.max_total_spawns_per_session,
        policy.limits.max_calls_per_minute,
        policy.limits.tool_token_ttl_seconds
    );
    vec![
        ("Agent tools", tools),
        ("Cross-session scope", scope),
        (
            "Child approval ceiling",
            approval_ceiling_label(policy.max_child_approval_policy).to_owned(),
        ),
        ("Allowed spawn targets", targets),
        ("Agent tool limits", limits),
    ]
}
