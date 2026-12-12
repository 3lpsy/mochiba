use gatehouse_wire::{
    ActorId, ApprovalPolicy, ExecutionTarget, HarnessKind, ProfileId, SessionAction,
    SessionIdentity,
};
use mochiba_accounts::ApiTokens;
use mochiba_state::{Gatehouse, Principal, Profile};
use std::sync::Arc;

pub async fn fixture() -> (tempfile::TempDir, Gatehouse, Principal, String) {
    let directory = tempfile::tempdir().unwrap();
    let authority = gatehouse_identity::IdentityAuthority::load_or_create(
        directory.path().join("identity"),
        mochiba_state::now(),
    )
    .unwrap();
    let attachments = Arc::new(
        mochiba_state::attachments::AttachmentStore::new(directory.path().join("attachments"))
            .unwrap(),
    );
    let server = Gatehouse::new(
        gatehouse_store::Store::connect("sqlite::memory:")
            .await
            .unwrap(),
        Arc::new(authority),
    )
    .with_attachments(attachments);
    let actor = ActorId::new();
    let token = "a".repeat(64);
    server.bootstrap(actor, &token).await.unwrap();
    let principal = server.authenticate(&token).await.unwrap();
    (directory, server, principal, token)
}
pub fn profile() -> Profile {
    Profile {
        id: ProfileId::new(),
        name: "test".into(),
        harnesses: [HarnessKind::Claude].into(),
        workspace_roots: vec!["/workspace".into()],
        execution: ExecutionTarget::Local {
            identity: SessionIdentity::Daemon,
        },
        runtime: gatehouse_wire::RuntimeConstraints::default(),
        enabled: true,
        max_sessions: 8,
        allowed_actions: [
            SessionAction::Start,
            SessionAction::Observe,
            SessionAction::SendInput,
            SessionAction::Terminate,
        ]
        .into(),
        approval_policies: [ApprovalPolicy::Untrusted].into(),
        skill_ids: std::collections::BTreeSet::default(),
        tunnel_ids: std::collections::BTreeSet::new(),
        secret_bindings: Vec::new(),
        assets: vec![],
        agent_tools: gatehouse_wire::AgentToolPolicy::default(),
        allowed_mcp_server_ids: std::collections::BTreeSet::new(),
        acp_agent_ids: std::collections::BTreeSet::new(),
    }
}
