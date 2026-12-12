use std::collections::BTreeSet;

use gatehouse_wire::{
    AgentToolAuditOutcome, AgentToolKind, AgentToolLimits, AgentToolPolicy, CrossSessionScope,
    SessionAgentToolOverride,
};

use super::format::{
    audit_outcome_label, build_narrowing_override, format_unix_time, is_denied_or_failed,
    is_terminal_child_status, parse_grant_ttl_seconds,
};

#[test]
fn narrowing_override_never_widens_ceiling_and_preserves_existing_restrictions() {
    let ceiling = AgentToolPolicy {
        enabled: true,
        allowed_tools: BTreeSet::from([
            AgentToolKind::ListSessions,
            AgentToolKind::ReadSessionTranscript,
        ]),
        cross_session_scope: CrossSessionScope::SameOwnerAnyProfile,
        allow_explicit_grants: true,
        limits: AgentToolLimits {
            max_spawn_depth: 3,
            ..AgentToolLimits::default()
        },
        ..AgentToolPolicy::default()
    };
    let existing = SessionAgentToolOverride {
        cross_session_scope: Some(CrossSessionScope::ChildrenOnly),
        limits: Some(AgentToolLimits {
            max_spawn_depth: 1,
            ..AgentToolLimits::default()
        }),
        ..SessionAgentToolOverride::default()
    };

    let patch = build_narrowing_override(
        &ceiling,
        Some(&existing),
        true,
        &BTreeSet::from([
            AgentToolKind::ListSessions,
            AgentToolKind::LaunchJitOrchestrator,
        ]),
        false,
    );
    assert!(patch.is_narrowing(&ceiling));
    assert_eq!(patch.enabled, None);
    assert_eq!(
        patch.allowed_tools,
        Some(BTreeSet::from([AgentToolKind::ListSessions]))
    );
    assert_eq!(patch.allow_explicit_grants, Some(false));
    assert_eq!(
        patch.cross_session_scope,
        Some(CrossSessionScope::ChildrenOnly)
    );
    assert_eq!(patch.limits.unwrap().max_spawn_depth, 1);
}

#[test]
fn grant_ttl_parser_rejects_invalid_or_zero_inputs() {
    assert_eq!(parse_grant_ttl_seconds(""), Ok(None));
    assert_eq!(parse_grant_ttl_seconds("  "), Ok(None));
    assert_eq!(parse_grant_ttl_seconds("60"), Ok(Some(3_600)));
    assert!(parse_grant_ttl_seconds("0").is_err());
    assert!(parse_grant_ttl_seconds("abc").is_err());
    assert!(parse_grant_ttl_seconds("20000").is_err());
}

#[test]
fn audit_outcome_and_time_formatting() {
    assert!(!is_denied_or_failed(&AgentToolAuditOutcome::Allowed));
    assert!(is_denied_or_failed(&AgentToolAuditOutcome::Denied {
        code: "scope_denied".to_owned(),
    }));
    assert_eq!(
        audit_outcome_label(&AgentToolAuditOutcome::Failed {
            code: "timeout".to_owned(),
        }),
        "Failed (timeout)"
    );
    assert_eq!(format_unix_time(3_661), "01:01:01Z");
    assert!(is_terminal_child_status("completed"));
    assert!(!is_terminal_child_status("running"));
}
