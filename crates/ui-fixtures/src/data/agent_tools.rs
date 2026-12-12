use std::collections::BTreeSet;

use gatehouse_wire::{
    AgentSpawnedChildView, AgentToolAuditOutcome, AgentToolAuditPage, AgentToolAuditRecord,
    AgentToolKind, AgentToolLimits, AgentToolPolicy, ApprovalPolicy, CrossSessionAccessGrant,
    CrossSessionGrantPage, CrossSessionPermission, CrossSessionScope, HarnessKind,
    SessionAgentToolOverride, SessionAgentToolsView, SessionId, SessionSpawnLineage, ThreadSection,
};
use uuid::Uuid;

use crate::data::common::{
    CLOCK_EPOCH_SECS, Catalog, Document, actor_id, profile_id, second_session_id, session_id,
};
use crate::data::session_models::SessionSummary;
use crate::data::sessions::sessions_catalog;

/// Deterministic `UUIDv7` for an agent-spawned child session on a registered orchestrator.
pub const SAMPLE_CHILD_SESSION_ID: &str = "01960000-0000-7000-8000-000000000105";

/// Deterministic `UUIDv7` for an agent-spawned child session on a JIT Kubernetes orchestrator.
pub const SAMPLE_JIT_CHILD_SESSION_ID: &str = "01960000-0000-7000-8000-000000000106";

pub fn child_session_id() -> SessionId {
    SAMPLE_CHILD_SESSION_ID
        .parse()
        .expect("static UUIDv7 child session id")
}

pub fn jit_child_session_id() -> SessionId {
    SAMPLE_JIT_CHILD_SESSION_ID
        .parse()
        .expect("static UUIDv7 jit child session id")
}

pub fn jit_child_lease_id() -> Uuid {
    Uuid::parse_str("01960000-0000-7000-8000-000000000502").expect("static UUIDv7 jit lease id")
}

pub fn sample_agent_tool_policy() -> AgentToolPolicy {
    AgentToolPolicy {
        enabled: true,
        allowed_tools: BTreeSet::from([
            AgentToolKind::ListSessions,
            AgentToolKind::ReadSessionTranscript,
            AgentToolKind::ReadSessionFiles,
            AgentToolKind::SendSessionMessage,
            AgentToolKind::LaunchChildSession,
            AgentToolKind::LaunchJitOrchestrator,
            AgentToolKind::StopChildSession,
        ]),
        cross_session_scope: CrossSessionScope::ChildrenOnly,
        allow_explicit_grants: true,
        allowed_session_ids: BTreeSet::new(),
        allowed_target_profiles: BTreeSet::from([profile_id()]),
        allowed_worker_templates: BTreeSet::from([
            "k8s-pod-runner".to_owned(),
            "kvm-docker".to_owned(),
        ]),
        max_child_approval_policy: Some(ApprovalPolicy::OnRequest),
        limits: AgentToolLimits {
            max_spawn_depth: 2,
            max_active_children: 4,
            max_total_spawns_per_session: 12,
            max_calls_per_minute: 60,
            tool_token_ttl_seconds: 900,
        },
    }
}

pub fn session_agent_tools_view(populated: bool) -> SessionAgentToolsView {
    if !populated {
        let disabled = AgentToolPolicy::default();
        return SessionAgentToolsView {
            session_id: session_id(),
            profile_policy: disabled.clone(),
            session_override: None,
            effective_policy: disabled,
            lineage: SessionSpawnLineage::root(session_id(), 0),
            active_children: 0,
        };
    }

    let profile_policy = sample_agent_tool_policy();
    let session_override = Some(SessionAgentToolOverride {
        allowed_tools: Some(BTreeSet::from([
            AgentToolKind::ListSessions,
            AgentToolKind::ReadSessionTranscript,
            AgentToolKind::ReadSessionFiles,
            AgentToolKind::LaunchChildSession,
            AgentToolKind::LaunchJitOrchestrator,
            AgentToolKind::StopChildSession,
        ])),
        ..SessionAgentToolOverride::default()
    });
    let effective_policy = session_override.as_ref().map_or_else(
        || profile_policy.clone(),
        |patch| profile_policy.intersect(patch),
    );

    SessionAgentToolsView {
        session_id: session_id(),
        profile_policy,
        session_override,
        effective_policy,
        lineage: SessionSpawnLineage {
            session_id: session_id(),
            parent_session_id: None,
            root_session_id: session_id(),
            spawn_depth: 0,
            inherited_max_spawn_depth: 2,
            total_spawns: 2,
            child_session_ids: vec![child_session_id(), jit_child_session_id()],
            worker_lease_id: None,
            template_id: None,
        },
        active_children: 2,
    }
}

pub fn session_agent_tool_grants(populated: bool) -> Vec<CrossSessionAccessGrant> {
    if !populated {
        return Vec::new();
    }
    vec![CrossSessionAccessGrant {
        source_session_id: session_id(),
        target_session_id: second_session_id(),
        owner_id: actor_id(),
        permissions: BTreeSet::from([
            CrossSessionPermission::ReadTranscript,
            CrossSessionPermission::ReadFiles,
        ]),
        created_by: actor_id(),
        created_at_unix_seconds: CLOCK_EPOCH_SECS.saturating_sub(600),
        expires_at_unix_seconds: Some(CLOCK_EPOCH_SECS + 3_000),
        revoked_at_unix_seconds: None,
    }]
}

pub fn active_agent_tool_grants(populated: bool) -> CrossSessionGrantPage {
    CrossSessionGrantPage {
        items: session_agent_tool_grants(populated),
        next: None,
    }
}

pub fn session_agent_tool_children(populated: bool) -> Vec<AgentSpawnedChildView> {
    if !populated {
        return Vec::new();
    }
    vec![
        AgentSpawnedChildView {
            session_id: child_session_id(),
            harness: HarnessKind::Codex,
            profile_id: profile_id(),
            machine_id: "worker-alpha".to_owned(),
            status: "running".to_owned(),
            spawn_depth: 1,
            worker_lease_id: None,
            template_id: None,
            backend: None,
            lease_state: None,
        },
        AgentSpawnedChildView {
            session_id: jit_child_session_id(),
            harness: HarnessKind::Claude,
            profile_id: profile_id(),
            machine_id: "jit-k8s-pod-01".to_owned(),
            status: "ready".to_owned(),
            spawn_depth: 1,
            worker_lease_id: Some(jit_child_lease_id()),
            template_id: Some("k8s-pod-runner".to_owned()),
            backend: Some("kubernetes".to_owned()),
            lease_state: Some("ready".to_owned()),
        },
    ]
}

pub fn session_agent_tool_audit(populated: bool) -> AgentToolAuditPage {
    if !populated {
        return AgentToolAuditPage {
            items: Vec::new(),
            next: None,
        };
    }
    AgentToolAuditPage {
        items: vec![
            AgentToolAuditRecord {
                id: "audit-003".to_owned(),
                recorded_at_unix_seconds: CLOCK_EPOCH_SECS.saturating_sub(15),
                session_id: session_id(),
                actor_id: actor_id(),
                tool: AgentToolKind::SendSessionMessage,
                target_session_id: Some(second_session_id()),
                target_template_id: None,
                target_path: None,
                outcome: AgentToolAuditOutcome::Denied {
                    code: "tool_disabled".to_owned(),
                },
                latency_ms: 4,
            },
            AgentToolAuditRecord {
                id: "audit-002".to_owned(),
                recorded_at_unix_seconds: CLOCK_EPOCH_SECS.saturating_sub(42),
                session_id: session_id(),
                actor_id: actor_id(),
                tool: AgentToolKind::LaunchJitOrchestrator,
                target_session_id: Some(jit_child_session_id()),
                target_template_id: Some("k8s-pod-runner".to_owned()),
                target_path: None,
                outcome: AgentToolAuditOutcome::Allowed,
                latency_ms: 1_840,
            },
            AgentToolAuditRecord {
                id: "audit-001".to_owned(),
                recorded_at_unix_seconds: CLOCK_EPOCH_SECS.saturating_sub(95),
                session_id: session_id(),
                actor_id: actor_id(),
                tool: AgentToolKind::ReadSessionFiles,
                target_session_id: Some(second_session_id()),
                target_template_id: None,
                target_path: Some("crates/apiclient/src/client.rs".to_owned()),
                outcome: AgentToolAuditOutcome::Allowed,
                latency_ms: 38,
            },
        ],
        next: None,
    }
}

pub fn sessions_catalog_with_agent_child() -> Catalog<SessionSummary> {
    let mut catalog = sessions_catalog(true);
    catalog.items.insert(
        1,
        Document {
            id: jit_child_session_id().to_string(),
            revision: 1,
            value: SessionSummary {
                id: jit_child_session_id(),
                owner_id: actor_id(),
                machine_id: "jit-k8s-pod-01".to_owned(),
                profile_id: profile_id(),
                harness: HarnessKind::Claude,
                workspace: "/srv/workspaces/demo-api".to_owned(),
                workspace_label: Some("demo-api".to_owned()),
                status: "ready".to_owned(),
                last_sequence: 3,
                end_status: None,
                title: "Verify JIT orchestrator build".to_owned(),
                archived: false,
                section: ThreadSection::Active,
                project: "demo-api".to_owned(),
                parent_session_id: Some(session_id()),
                spawn_depth: 1,
                spawned_by_agent: true,
            },
        },
    );
    catalog
}
