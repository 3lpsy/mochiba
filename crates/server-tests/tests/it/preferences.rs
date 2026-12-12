use gatehouse_wire::{
    ActorId, ApprovalPolicy, ExecutionTarget, HarnessKind, MyAccount, ProfileId, SessionAction,
    SessionIdentity, UserPreferences,
};
use mochiba_accounts::{CreateUser, IssueToken, prelude::*};
use mochiba_sessions::SessionPolicy as _;
use mochiba_state::{Principal, Profile, ServerError};
use std::collections::BTreeSet;

fn profile() -> Profile {
    Profile {
        id: ProfileId::new(),
        name: "Development".into(),
        harnesses: [HarnessKind::Claude].into(),
        workspace_roots: vec!["/workspace".into()],
        execution: ExecutionTarget::Local {
            identity: SessionIdentity::Daemon,
        },
        runtime: gatehouse_wire::RuntimeConstraints::default(),
        enabled: true,
        max_sessions: 8,
        allowed_actions: [SessionAction::Start].into(),
        approval_policies: [ApprovalPolicy::OnRequest].into(),
        assets: vec![],
        skill_ids: std::collections::BTreeSet::default(),
        tunnel_ids: std::collections::BTreeSet::new(),
        secret_bindings: Vec::new(),
        agent_tools: gatehouse_wire::AgentToolPolicy::default(),
        allowed_mcp_server_ids: std::collections::BTreeSet::new(),
        acp_agent_ids: std::collections::BTreeSet::new(),
    }
}

#[tokio::test]
async fn defaults_are_personal_revisioned_and_authorized() {
    let (_dir, server, admin, _) = mochiba_testkit::fixture().await;
    let first = profile();
    let second = profile();
    server
        .put_profile(&admin, None, first.clone())
        .await
        .unwrap();
    server
        .put_profile(&admin, None, second.clone())
        .await
        .unwrap();
    let user = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        profiles: [first.id].into(),
        targets: ["local".into()].into(),
    };
    server
        .create_user(
            &admin,
            CreateUser {
                principal: user.clone(),
                username: "member".into(),
                password: None,
            },
        )
        .await
        .unwrap();
    let own = server
        .set_user_preferences(
            &admin,
            None,
            UserPreferences {
                default_profile_id: Some(second.id),
            },
        )
        .await
        .unwrap();
    assert_eq!(own.effective_default_profile_id, Some(second.id));
    assert_eq!(
        server
            .user_preferences(&user)
            .await
            .unwrap()
            .value
            .default_profile_id,
        None
    );
    assert!(matches!(
        server
            .set_user_preferences(
                &user,
                None,
                UserPreferences {
                    default_profile_id: Some(second.id)
                }
            )
            .await,
        Err(ServerError::Forbidden)
    ));
    server
        .set_user_preferences(
            &user,
            None,
            UserPreferences {
                default_profile_id: Some(first.id),
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        server
            .set_user_preferences(&user, None, UserPreferences::default())
            .await,
        Err(ServerError::Conflict)
    ));
    assert_eq!(server.user_preferences(&admin).await.unwrap(), own);
    let info = server.my_account(&user).await.unwrap();
    assert_eq!(info.username, "member");
    assert!(!info.has_password);
    assert!(!info.is_admin);
}

#[tokio::test]
async fn unavailable_defaults_fall_back_without_losing_the_saved_choice() {
    let (_dir, server, admin, _) = mochiba_testkit::fixture().await;
    let mut first = profile();
    let second = profile();
    server
        .put_profile(&admin, None, first.clone())
        .await
        .unwrap();
    server
        .put_profile(&admin, None, second.clone())
        .await
        .unwrap();
    server
        .set_user_preferences(
            &admin,
            None,
            UserPreferences {
                default_profile_id: Some(first.id),
            },
        )
        .await
        .unwrap();
    first.enabled = false;
    server
        .put_profile(
            &admin,
            Some(
                server
                    .store
                    .get("profiles", &first.id.to_string())
                    .await
                    .unwrap()
                    .unwrap()
                    .revision,
            ),
            first.clone(),
        )
        .await
        .unwrap();
    let record = server.user_preferences(&admin).await.unwrap();
    assert!(record.is_default_unavailable);
    assert_eq!(record.effective_default_profile_id, Some(second.id));
    assert_eq!(record.value.default_profile_id, Some(first.id));
}

#[tokio::test]
async fn preferences_http_uses_current_actor_and_requires_authentication() {
    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };
    use tower::ServiceExt;
    let (_dir, server, admin, token) = mochiba_testkit::fixture().await;
    let user = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        profiles: BTreeSet::default(),
        targets: BTreeSet::default(),
    };
    server
        .create_user(
            &admin,
            CreateUser {
                principal: user.clone(),
                username: "other".into(),
                password: None,
            },
        )
        .await
        .unwrap();
    let user_token = server
        .issue_token(
            &admin,
            IssueToken {
                principal: user,
                expires_at: mochiba_state::now() + 60,
            },
        )
        .await
        .unwrap();
    let router = mochiba_router::router(server);
    let response = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/me/preferences")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), 401);
    for token in [token, user_token] {
        let response = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/me/account")
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        let bytes = to_bytes(response.into_body(), 65536).await.unwrap();
        let info: MyAccount = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(info.is_admin, info.actor_id == admin.actor_id);
    }
}
