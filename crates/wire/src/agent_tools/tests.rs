use std::collections::BTreeSet;

use crate::{
    ActorId, AgentToolAuditOutcome, AgentToolAuditRecord, AgentToolKind, AgentToolLimits,
    AgentToolPolicy, AgentToolsLaunchGrant, ApprovalPolicy, CreateCrossSessionGrant,
    CrossSessionAccessGrant, CrossSessionPermission, CrossSessionScope, EnsureValid, ProfileId,
    RequestId, SessionAgentToolOverride, SessionId, SessionSpawnLineage, approval_policy_rank,
    strictest_approval_policy,
};

#[test]
fn default_policy_is_fail_closed_and_valid() {
    let policy = AgentToolPolicy::default();
    assert!(!policy.enabled);
    assert!(policy.allowed_tools.is_empty());
    assert_eq!(policy.cross_session_scope, CrossSessionScope::None);
    assert!(!policy.allow_explicit_grants);
    assert!(policy.ensure_valid().is_ok());
}

#[test]
fn limits_validation_enforces_hard_ceilings() {
    let mut limits = AgentToolLimits {
        max_spawn_depth: 6,
        ..AgentToolLimits::default()
    };
    assert!(limits.ensure_valid().is_err());

    limits = AgentToolLimits {
        max_active_children: 17,
        ..AgentToolLimits::default()
    };
    assert!(limits.ensure_valid().is_err());

    limits = AgentToolLimits {
        max_total_spawns_per_session: 65,
        ..AgentToolLimits::default()
    };
    assert!(limits.ensure_valid().is_err());

    limits = AgentToolLimits {
        max_calls_per_minute: 0,
        ..AgentToolLimits::default()
    };
    assert!(limits.ensure_valid().is_err());

    limits = AgentToolLimits {
        tool_token_ttl_seconds: 59,
        ..AgentToolLimits::default()
    };
    assert!(limits.ensure_valid().is_err());

    limits = AgentToolLimits {
        tool_token_ttl_seconds: 3_601,
        ..AgentToolLimits::default()
    };
    assert!(limits.ensure_valid().is_err());
}

#[test]
fn policy_rejects_excessive_targets_and_invalid_templates() {
    let mut policy = AgentToolPolicy::default();
    policy
        .allowed_worker_templates
        .insert("bad/template".into());
    assert!(policy.ensure_valid().is_err());

    let mut policy = AgentToolPolicy::default();
    for _ in 0..33 {
        policy.allowed_target_profiles.insert(ProfileId::new());
    }
    assert!(policy.ensure_valid().is_err());
}

#[test]
fn override_narrowing_and_intersection() {
    let profile_a = ProfileId::new();
    let profile_b = ProfileId::new();
    let ceiling = AgentToolPolicy {
        enabled: true,
        allowed_tools: BTreeSet::from([
            AgentToolKind::ListSessions,
            AgentToolKind::ReadSessionTranscript,
            AgentToolKind::LaunchChildSession,
        ]),
        cross_session_scope: CrossSessionScope::SameOwnerSameProfile,
        allow_explicit_grants: true,
        allowed_session_ids: BTreeSet::new(),
        allowed_target_profiles: BTreeSet::from([profile_a]),
        allowed_worker_templates: BTreeSet::from(["k8s-worker".into()]),
        max_child_approval_policy: Some(ApprovalPolicy::OnRequest),
        limits: AgentToolLimits {
            max_spawn_depth: 2,
            max_active_children: 4,
            max_total_spawns_per_session: 8,
            max_calls_per_minute: 60,
            tool_token_ttl_seconds: 900,
        },
    };

    let narrow = SessionAgentToolOverride {
        allowed_tools: Some(BTreeSet::from([AgentToolKind::ListSessions])),
        cross_session_scope: Some(CrossSessionScope::ChildrenOnly),
        max_child_approval_policy: Some(ApprovalPolicy::Untrusted),
        limits: Some(AgentToolLimits {
            max_spawn_depth: 1,
            max_active_children: 2,
            max_total_spawns_per_session: 5,
            max_calls_per_minute: 30,
            tool_token_ttl_seconds: 300,
        }),
        ..SessionAgentToolOverride::default()
    };
    assert!(narrow.is_narrowing(&ceiling));
    let effective = ceiling.intersect(&narrow);
    assert_eq!(
        effective.allowed_tools,
        BTreeSet::from([AgentToolKind::ListSessions])
    );
    assert_eq!(
        effective.cross_session_scope,
        CrossSessionScope::ChildrenOnly
    );
    assert_eq!(
        effective.max_child_approval_policy,
        Some(ApprovalPolicy::Untrusted)
    );
    assert_eq!(effective.limits.max_spawn_depth, 1);

    let widening_tools = SessionAgentToolOverride {
        allowed_tools: Some(BTreeSet::from([AgentToolKind::StopChildSession])),
        ..SessionAgentToolOverride::default()
    };
    assert!(!widening_tools.is_narrowing(&ceiling));
    assert!(ceiling.intersect(&widening_tools).allowed_tools.is_empty());

    let widening_scope = SessionAgentToolOverride {
        cross_session_scope: Some(CrossSessionScope::SameOwnerAnyProfile),
        ..SessionAgentToolOverride::default()
    };
    assert!(!widening_scope.is_narrowing(&ceiling));
    assert_eq!(
        ceiling.intersect(&widening_scope).cross_session_scope,
        CrossSessionScope::SameOwnerSameProfile
    );

    let widening_approval = SessionAgentToolOverride {
        max_child_approval_policy: Some(ApprovalPolicy::FullAccess),
        ..SessionAgentToolOverride::default()
    };
    assert!(!widening_approval.is_narrowing(&ceiling));
    assert_eq!(
        ceiling
            .intersect(&widening_approval)
            .max_child_approval_policy,
        Some(ApprovalPolicy::OnRequest)
    );

    let widening_profile = SessionAgentToolOverride {
        allowed_target_profiles: Some(BTreeSet::from([profile_b])),
        ..SessionAgentToolOverride::default()
    };
    assert!(!widening_profile.is_narrowing(&ceiling));
    assert!(
        ceiling
            .intersect(&widening_profile)
            .allowed_target_profiles
            .is_empty()
    );
}

#[test]
fn approval_policy_ordering_is_strict() {
    let ordered = [
        ApprovalPolicy::Never,
        ApprovalPolicy::Untrusted,
        ApprovalPolicy::OnRequest,
        ApprovalPolicy::OnFailure,
        ApprovalPolicy::Auto,
        ApprovalPolicy::FullAccess,
    ];
    for window in ordered.windows(2) {
        assert!(approval_policy_rank(window[0]) < approval_policy_rank(window[1]));
        assert_eq!(strictest_approval_policy(window[0], window[1]), window[0]);
        assert_eq!(strictest_approval_policy(window[1], window[0]), window[0]);
    }
}

#[test]
fn grant_lineage_audit_and_launch_grant_validation() {
    let source = SessionId::new();
    let target = SessionId::new();
    let owner = ActorId::new();
    let grant = CrossSessionAccessGrant {
        source_session_id: source,
        target_session_id: target,
        owner_id: owner,
        permissions: BTreeSet::from([CrossSessionPermission::ReadTranscript]),
        created_by: owner,
        created_at_unix_seconds: 100,
        expires_at_unix_seconds: Some(200),
        revoked_at_unix_seconds: None,
    };
    assert!(grant.ensure_valid().is_ok());
    assert!(grant.is_active(150));
    assert!(!grant.is_active(200));

    let self_grant = CrossSessionAccessGrant {
        target_session_id: source,
        ..grant
    };
    assert!(self_grant.ensure_valid().is_err());

    let create = CreateCrossSessionGrant {
        target_session_id: target,
        permissions: BTreeSet::from([CrossSessionPermission::ReadFiles]),
        expires_in_seconds: Some(30),
    };
    assert!(create.ensure_valid().is_err());

    let lineage = SessionSpawnLineage::root(source, 2);
    assert!(lineage.ensure_valid().is_ok());

    let launch_grant = AgentToolsLaunchGrant {
        enabled: true,
        allowed_tools: BTreeSet::from([AgentToolKind::ListSessions]),
        token_grant_id: RequestId::new(),
        expires_at_unix_seconds: 1_000,
    };
    assert!(launch_grant.ensure_valid().is_ok());

    let audit = AgentToolAuditRecord {
        id: "00000000000000000001-00000001-abcd".into(),
        recorded_at_unix_seconds: 1_000,
        session_id: source,
        actor_id: owner,
        tool: AgentToolKind::ReadSessionFiles,
        target_session_id: Some(target),
        target_template_id: Some("k8s-runner".into()),
        target_path: Some("src/lib.rs".into()),
        outcome: AgentToolAuditOutcome::Allowed,
        latency_ms: 12,
    };
    assert!(audit.ensure_valid().is_ok());

    let mut bad_audit = audit;
    bad_audit.target_template_id = Some("bad/template".into());
    assert!(bad_audit.ensure_valid().is_err());

    for tool in AgentToolKind::ALL {
        assert_eq!(AgentToolKind::from_mcp_name(tool.mcp_name()), Some(tool));
    }
}
