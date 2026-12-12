use gatehouse_conversation::{ChildTarget, DelegateTask, RestoreScope};
use gatehouse_wire::RequestId;

use crate::admission::validate_request;

#[test]
fn child_target_enforces_strict_xor_between_machine_and_worker_template() {
    let base = |target: ChildTarget| DelegateTask {
        id: RequestId::new(),
        sequence: 1,
        prompt: "Review this change".into(),
        scope: RestoreScope::Conversation,
        is_review: true,
        targets: vec![target],
    };

    // Neither machine_id nor worker_template_id -> rejected.
    assert!(
        validate_request(&base(ChildTarget {
            machine_id: None,
            worker_template_id: None,
            agent: None,
            workspace_path: Some("/workspace/a".into()),
            workspace_id: None,
        }))
        .is_err()
    );

    // Both machine_id and worker_template_id -> rejected.
    assert!(
        validate_request(&base(ChildTarget {
            machine_id: Some("m1".into()),
            worker_template_id: Some("jit-1".into()),
            agent: None,
            workspace_path: Some("/workspace/a".into()),
            workspace_id: None,
        }))
        .is_err()
    );

    // Registered machine only -> accepted.
    assert!(
        validate_request(&base(ChildTarget {
            machine_id: Some("m1".into()),
            worker_template_id: None,
            agent: None,
            workspace_path: Some("/workspace/a".into()),
            workspace_id: None,
        }))
        .is_ok()
    );

    // JIT worker template only -> accepted.
    assert!(
        validate_request(&base(ChildTarget {
            machine_id: None,
            worker_template_id: Some("jit-k8s".into()),
            agent: None,
            workspace_path: None,
            workspace_id: None,
        }))
        .is_ok()
    );
}

#[test]
fn jit_default_workspace_skips_conversation_and_files_scope() {
    use gatehouse_conversation::ForkCheckpoint;
    use gatehouse_wire::{
        AgentToolPolicy, ApprovalPolicy, ExecutionTarget, HarnessKind, ProfileId,
        RuntimeConstraints, SessionAction, SessionId,
    };
    use mochiba_state::Profile;
    use std::collections::BTreeSet;

    let profile = Profile {
        id: ProfileId::new(),
        name: "jit".into(),
        harnesses: [HarnessKind::Claude].into(),
        workspace_roots: vec!["/srv/work".into()],
        execution: ExecutionTarget::Docker {
            image: format!("registry.invalid/claude@sha256:{}", "a".repeat(64)),
            uid: 1_000,
            gid: 1_000,
        },
        runtime: RuntimeConstraints::default(),
        enabled: true,
        max_sessions: 4,
        allowed_actions: [SessionAction::Start, SessionAction::SendInput].into(),
        approval_policies: [ApprovalPolicy::OnRequest].into(),
        skill_ids: BTreeSet::new(),
        tunnel_ids: BTreeSet::new(),
        secret_bindings: Vec::new(),
        assets: Vec::new(),
        agent_tools: AgentToolPolicy::default(),
        allowed_mcp_server_ids: BTreeSet::new(),
        acp_agent_ids: BTreeSet::new(),
    };

    let mut conv_only = ForkCheckpoint {
        destination: SessionId::new(),
        launch_id: gatehouse_wire::CommandId::new(),
        machine_id: "jit-1".into(),
        scope: RestoreScope::Conversation,
        is_review: false,
        target: None,
        workspace_path: None,
        workspace_id: None,
    };
    crate::jobs::apply_jit_default_workspace(&mut conv_only, &profile).unwrap();
    assert_eq!(conv_only.workspace_path.as_deref(), Some("/srv/work"));

    let mut with_files = ForkCheckpoint {
        destination: SessionId::new(),
        launch_id: gatehouse_wire::CommandId::new(),
        machine_id: "jit-1".into(),
        scope: RestoreScope::ConversationAndFiles,
        is_review: false,
        target: None,
        workspace_path: None,
        workspace_id: None,
    };
    crate::jobs::apply_jit_default_workspace(&mut with_files, &profile).unwrap();
    assert_eq!(with_files.workspace_path, None);
}
