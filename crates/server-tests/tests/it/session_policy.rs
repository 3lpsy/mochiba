use gatehouse_wire::{
    ApprovalPolicy, AssetKind, AssetPlacement, ExecutionTarget, HarnessKind, ProfileId,
    ResolvedAsset, SessionAction, SessionIdentity,
};
use mochiba_sessions::SessionPolicy;
use mochiba_state::{Profile, ServerError};

fn profile() -> Profile {
    Profile {
        id: ProfileId::new(),
        name: "Team Claude workbench".into(),
        harnesses: [HarnessKind::Claude].into(),
        workspace_roots: vec!["/workspace".into()],
        execution: ExecutionTarget::Local {
            identity: SessionIdentity::Daemon,
        },
        runtime: gatehouse_wire::RuntimeConstraints::default(),
        enabled: true,
        max_sessions: 4,
        allowed_actions: [SessionAction::Start, SessionAction::Observe].into(),
        approval_policies: [ApprovalPolicy::OnRequest].into(),
        skill_ids: std::collections::BTreeSet::default(),
        tunnel_ids: std::collections::BTreeSet::new(),
        secret_bindings: Vec::new(),
        assets: vec![],
        agent_tools: gatehouse_wire::AgentToolPolicy::default(),
        allowed_mcp_server_ids: std::collections::BTreeSet::new(),
        acp_agent_ids: std::collections::BTreeSet::new(),
    }
}

#[tokio::test]
async fn profile_display_names_and_start_permission_are_validated_before_saving() {
    let (_dir, server, admin, _) = mochiba_testkit::fixture().await;
    let valid = profile();
    server
        .put_profile(&admin, None, valid.clone())
        .await
        .unwrap();
    let saved = server
        .store
        .get("profiles", &valid.id.to_string())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.value["name"], "Team Claude workbench");
    for name in [" ".to_owned(), "a".repeat(257), "invalid\nname".to_owned()] {
        let mut invalid = profile();
        invalid.name = name;
        assert!(matches!(
            server.put_profile(&admin, None, invalid).await,
            Err(ServerError::Invalid)
        ));
    }
    let mut invalid = profile();
    invalid.allowed_actions.remove(&SessionAction::Start);
    assert!(matches!(
        server.put_profile(&admin, None, invalid).await,
        Err(ServerError::Invalid)
    ));
    let mut user = admin.clone();
    user.is_admin = false;
    assert!(matches!(
        server.put_profile(&user, None, profile()).await,
        Err(ServerError::Forbidden)
    ));
}

#[tokio::test]
async fn profile_asset_collections_cannot_exceed_session_launch_limits() {
    let (_dir, server, admin, _) = mochiba_testkit::fixture().await;
    let mut too_many = profile();
    too_many.assets = (0..1001)
        .map(|index| {
            ResolvedAsset::new(
                AssetKind::Instruction,
                AssetPlacement::Home,
                format!("instructions/{index}"),
                Vec::new(),
            )
        })
        .collect();
    assert!(matches!(
        server.put_profile(&admin, None, too_many).await,
        Err(ServerError::Invalid)
    ));
    let mut too_large = profile();
    let asset = ResolvedAsset::new(
        AssetKind::Instruction,
        AssetPlacement::Home,
        "instructions",
        vec![b'a'; 1_048_576],
    );
    too_large.assets = (0..33)
        .map(|index| {
            let mut value = asset.clone();
            value.target = format!("instructions/{index}");
            value
        })
        .collect();
    assert!(matches!(
        server.put_profile(&admin, None, too_large).await,
        Err(ServerError::Invalid)
    ));
}
