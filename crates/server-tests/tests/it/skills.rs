use gatehouse_wire::{SkillDefinition, SkillSource};
use mochiba_sessions::{SessionAdmission, SessionPolicy};
use mochiba_skills::SkillService;
#[tokio::test]
async fn writes_require_admin_and_failed_refresh_preserves_cached_content() {
    let (_directory, server, admin, _) = mochiba_testkit::fixture().await;
    let user = mochiba_state::Principal {
        actor_id: gatehouse_wire::ActorId::new(),
        is_admin: false,
        profiles: std::collections::BTreeSet::default(),
        targets: std::collections::BTreeSet::default(),
    };
    let definition = SkillDefinition::new_skill(
        "review",
        "Review",
        SkillSource::Inline {
            content: "# Review".into(),
        },
        true,
    );
    assert!(matches!(
        server.put_skill(&user, None, definition.clone()).await,
        Err(mochiba_state::ServerError::Forbidden)
    ));
    server.put_skill(&admin, None, definition).await.unwrap();
    let (doc, mut skill): (_, gatehouse_wire::CachedSkill) =
        server.document("skills", "review").await.unwrap();
    skill.definition.source = SkillSource::Url {
        url: "https://127.0.0.1/skill".into(),
    };
    server
        .save("skills", "review", Some(doc.revision), &skill)
        .await
        .unwrap();
    let before = server.store.get("skills", "review").await.unwrap().unwrap();
    let before_skill: gatehouse_wire::CachedSkill =
        serde_json::from_value(before.value.clone()).unwrap();
    assert!(
        server
            .refresh_skill(&admin, "review", before.revision)
            .await
            .is_err()
    );
    let (_, after): (_, gatehouse_wire::CachedSkill) =
        server.document("skills", "review").await.unwrap();
    assert_eq!(after.content, before_skill.content);
    assert_eq!(after.sha256, before_skill.sha256);
    assert_eq!(after.file_digests, before_skill.file_digests);
    assert_eq!(after.fetched_at, before_skill.fetched_at);
    assert!(matches!(
        after.last_fetch_status,
        gatehouse_wire::AssetFetchStatus::Failed { ref code, .. } if code == "private_network_denied"
    ));
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn profile_enablement_pins_content_and_validates_references() {
    let (_directory, server, admin, _) = mochiba_testkit::fixture().await;
    let mut profile = mochiba_testkit::profile();
    profile.name = "Profile".into();
    profile.max_sessions = 1;
    profile.allowed_actions = [gatehouse_wire::SessionAction::Start].into();
    profile.skill_ids = ["review".into()].into();
    assert!(matches!(
        server.put_profile(&admin, None, profile.clone()).await,
        Err(mochiba_state::ServerError::NotFound)
    ));
    let mut definition = SkillDefinition::new_skill(
        "review",
        "Review",
        SkillSource::Inline {
            content: "# Review".into(),
        },
        true,
    );
    server
        .put_skill(&admin, None, definition.clone())
        .await
        .unwrap();
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();
    let files = server.profile_skills(&profile).await.unwrap();
    assert_eq!(files[0].placement, gatehouse_wire::AssetPlacement::Harness);
    assert_eq!(files[0].target, "review/SKILL.md");
    assert_eq!(files[0].content, b"# Review");
    let revision = server
        .store
        .get("skills", "review")
        .await
        .unwrap()
        .unwrap()
        .revision;
    let id = gatehouse_wire::SessionId::new();
    let request = gatehouse_wire::StartSessionEnvelope {
        actor_id: admin.actor_id,
        idempotency_key: gatehouse_wire::CommandId::new(),
        request: gatehouse_wire::StartSessionRequest {
            session_id: id,
            owner_id: admin.actor_id,
            profile_id: profile.id,
            harness: gatehouse_wire::HarnessKind::Claude,
            workspace: "/workspace".into(),
            execution: profile.execution.clone(),
            options: gatehouse_wire::HarnessOptions {
                approval_policy: gatehouse_wire::ApprovalPolicy::Untrusted,
                ..Default::default()
            },
            assets: vec![],
            allowed_actions: profile.allowed_actions.clone(),
        },
    };
    let mut resolved = request.clone();
    resolved.request.assets = files;
    let session = mochiba_state::SessionRecord {
        id,
        owner_id: admin.actor_id,
        machine_id: "worker".into(),
        start: resolved.clone(),
        status: "pending".into(),
        failure_reason: None,
        last_sequence: 0,
        last_worker_sequence: None,
        started_runtime_epoch: None,
        credential_requests: vec![],
        profile_credential_requests: Vec::new(),
        remote_assets: Vec::new(),
        remote_asset_credential_requests: Vec::new(),
        external_mcp_servers: Vec::new(),
        external_mcp_credential_requests: Vec::new(),
        inline_catalog_asset_count: 1,
        revocation_pending: false,
        revocation_reason: None,
        pending_network_prompts: std::collections::BTreeSet::new(),
        has_pending_tool_approval: false,
        pre_approval_status: None,
        parent_session_id: None,
        spawn_depth: 0,
        spawned_by_agent: false,
        owner_auth_epoch: None,
        egress_placement: gatehouse_wire::EgressPlacement::default(),
        egress_credential_ids: Vec::new(),
    };
    server
        .save("sessions", &id.to_string(), None, &session)
        .await
        .unwrap();
    definition.enabled = false;
    server
        .put_skill(&admin, Some(revision), definition)
        .await
        .unwrap();
    server
        .start_session(&admin, "worker", request)
        .await
        .unwrap();
    let (_, retained): (_, mochiba_state::SessionRecord) =
        server.document("sessions", &id.to_string()).await.unwrap();
    assert_eq!(retained.start, resolved);
    let skills = server.profile_skills(&profile).await.unwrap();
    assert!(skills.is_empty(), "not empty: {skills:?}");
    profile.skill_ids.clear();
    let skills = server.profile_skills(&profile).await.unwrap();
    assert!(skills.is_empty(), "not empty: {skills:?}");
}
