use std::collections::BTreeSet;

use gatehouse_wire::{AgentToolKind, AgentToolPolicy, ApprovalPolicy, CrossSessionScope};

use super::labels::{
    approval_ceiling_label, approval_ceiling_value, parse_approval_ceiling, parse_scope,
    profile_summary_rows, scope_value,
};
use super::profile::ensure_agent_tools_policy;

#[test]
fn scope_and_approval_ceiling_roundtrip() {
    for scope in [
        CrossSessionScope::None,
        CrossSessionScope::ChildrenOnly,
        CrossSessionScope::SameOwnerSameProfile,
        CrossSessionScope::SameOwnerAnyProfile,
    ] {
        assert_eq!(parse_scope(scope_value(scope)), scope);
    }
    for ceiling in [
        None,
        Some(ApprovalPolicy::Never),
        Some(ApprovalPolicy::Untrusted),
        Some(ApprovalPolicy::OnRequest),
        Some(ApprovalPolicy::OnFailure),
        Some(ApprovalPolicy::Auto),
        Some(ApprovalPolicy::FullAccess),
    ] {
        assert_eq!(
            parse_approval_ceiling(approval_ceiling_value(ceiling)),
            ceiling
        );
        assert_ne!(approval_ceiling_label(ceiling), "");
    }
}

#[test]
fn policy_validation_and_summary_rows_reflect_enabled_state() {
    let disabled = AgentToolPolicy::default();
    assert!(ensure_agent_tools_policy(&disabled).is_ok());
    assert_eq!(
        profile_summary_rows(&disabled),
        vec![("Agent tools", "Disabled".to_owned())]
    );

    let mut enabled = AgentToolPolicy {
        enabled: true,
        allowed_tools: BTreeSet::from([
            AgentToolKind::ListSessions,
            AgentToolKind::LaunchJitOrchestrator,
        ]),
        cross_session_scope: CrossSessionScope::ChildrenOnly,
        allow_explicit_grants: true,
        max_child_approval_policy: Some(ApprovalPolicy::OnRequest),
        ..AgentToolPolicy::default()
    };
    assert!(ensure_agent_tools_policy(&enabled).is_ok());
    let rows = profile_summary_rows(&enabled);
    assert_eq!(rows.len(), 5);
    assert!(rows[0].1.contains("2 tools"));
    assert!(rows[1].1.contains("Children only"));
    assert_eq!(rows[2].1, "On request");

    enabled.limits.max_spawn_depth = 9;
    let err = ensure_agent_tools_policy(&enabled).unwrap_err();
    assert_eq!(err.0, "agent_tools");
}
