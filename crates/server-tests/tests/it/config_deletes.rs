use crate::conversation::workflow_fixture;
use axum::http::StatusCode;
use gatehouse_wire::{ActorId, RequestId, SkillDefinition, SkillSource};
use mochiba_accounts::{ApiTokens as _, CreateUser, IssueToken, UserAccounts as _};
use mochiba_sessions::SessionPolicy as _;
use mochiba_skills::SkillService as _;
use mochiba_state::{Gatehouse, Principal, ServerError};
use mochiba_workflows::{
    WorkflowDefinitions as _, WorkflowRecords as _, WorkflowRuns as _,
    WorkflowWebhookManagement as _,
};
use serde_json::{Value, json};
use wire_workflows::{SaveWorkflow, WorkflowDefinition, WorkflowTarget};

async fn call(server: &Gatehouse, token: &str, method: &str, path: &str) -> (StatusCode, Value) {
    call_with(server, token, method, path, Value::Null).await
}

async fn call_with(
    server: &Gatehouse,
    token: &str,
    method: &str,
    path: &str,
    body: Value,
) -> (StatusCode, Value) {
    let authorization = format!("Bearer {token}");
    let (status, _, body) = mochiba_testkit::send(
        mochiba_router::router(server.clone()),
        method,
        path,
        &[("authorization", authorization.as_str())],
        body,
    )
    .await;
    (status, body)
}

async fn member_token(server: &Gatehouse, admin: &Principal) -> String {
    let member = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        profiles: std::collections::BTreeSet::new(),
        targets: std::collections::BTreeSet::new(),
    };
    server
        .create_user(
            admin,
            CreateUser {
                principal: member.clone(),
                username: "member".into(),
                password: None,
            },
        )
        .await
        .unwrap();
    server
        .issue_token(
            admin,
            IssueToken {
                principal: member,
                expires_at: mochiba_state::now() + 300,
            },
        )
        .await
        .unwrap()
}

#[tokio::test]
async fn a_skill_named_by_a_profile_cannot_be_deleted() {
    let (_directory, server, admin, token) = mochiba_testkit::fixture().await;
    let member = member_token(&server, &admin).await;
    let skill = SkillDefinition::new_skill(
        "review",
        "Review",
        SkillSource::Inline {
            content: "# Review".into(),
        },
        true,
    );
    let saved = server.put_skill(&admin, None, skill).await.unwrap();
    let mut profile = mochiba_testkit::profile();
    profile.skill_ids = ["review".into()].into();
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();
    let path = |revision: u64| format!("/api/v1/skills/review?expected_revision={revision}");

    let (status, _) = call(&server, &member, "DELETE", &path(saved.revision)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = call(&server, &token, "DELETE", &path(saved.revision)).await;
    assert_eq!(status, StatusCode::CONFLICT);

    let (document, _) = server
        .document::<Value>("profiles", &profile.id.to_string())
        .await
        .unwrap();
    profile.skill_ids.clear();
    server
        .put_profile(&admin, Some(document.revision), profile)
        .await
        .unwrap();
    let (status, _) = call(&server, &token, "DELETE", &path(saved.revision + 1)).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, body) = call(&server, &token, "DELETE", &path(saved.revision)).await;
    assert_eq!((status, body), (StatusCode::NO_CONTENT, Value::Null));
    let (status, _) = call(&server, &token, "GET", "/api/v1/skills/review").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = call(&server, &token, "DELETE", &path(saved.revision)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_rate_card_reads_by_id_and_deletes_at_its_revision() {
    let (_directory, server, admin, token) = mochiba_testkit::fixture().await;
    let member = member_token(&server, &admin).await;
    let card = json!({
        "revision": "standard-v1",
        "unit": "USD",
        "rates": [{"category": "input", "micro_units_per_token": 1000}]
    });
    let (status, saved) = call_with(
        &server,
        &token,
        "PUT",
        "/api/v1/ratecards/std",
        json!({"expected_revision": null, "value": card}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let revision = saved["revision"].as_u64().unwrap();

    let (status, read) = call(&server, &token, "GET", "/api/v1/ratecards/std").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(read, json!({"revision": revision, "value": card}));
    let (status, _) = call(&server, &member, "GET", "/api/v1/ratecards/std").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let path = |revision: u64| format!("/api/v1/ratecards/std?expected_revision={revision}");
    let (status, _) = call(&server, &member, "DELETE", &path(revision)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = call(&server, &token, "DELETE", &path(revision + 1)).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = call(&server, &token, "DELETE", &path(revision)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = call(&server, &token, "GET", "/api/v1/ratecards/std").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = call(&server, &token, "DELETE", &path(revision)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, recreated) = call_with(
        &server,
        &token,
        "PUT",
        "/api/v1/ratecards/std",
        json!({"expected_revision": null, "value": card}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(recreated["revision"].as_u64().unwrap() > revision);
}

#[tokio::test]
async fn a_network_delete_of_an_absent_record_is_not_found() {
    let (_directory, server, _admin, token) = mochiba_testkit::fixture().await;
    for path in [
        "/api/v1/network/policies/absent",
        "/api/v1/network/tunnels/absent",
    ] {
        let (status, _) = call_with(
            &server,
            &token,
            "DELETE",
            path,
            json!({"expected_revision": 1}),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
    }
}

#[tokio::test]
async fn a_workflow_deletes_only_when_idle_and_takes_its_webhook() {
    let (_dir, server, actor, start, _) = workflow_fixture().await;
    let id = RequestId::new();
    let saved = server
        .save_workflow(
            &actor,
            id,
            SaveWorkflow {
                revision: None,
                definition: WorkflowDefinition {
                    name: "Nightly".into(),
                    source_session: start.request.session_id,
                    target: WorkflowTarget::Thread,
                    steps: vec!["Summarize".into()],
                    schedule: None,
                },
            },
        )
        .await
        .unwrap();
    assert_eq!(server.workflow(&actor, id).await.unwrap(), saved);
    let stranger = Principal {
        actor_id: ActorId::new(),
        ..actor.clone()
    };
    assert!(matches!(
        server.workflow(&stranger, id).await,
        Err(ServerError::NotFound)
    ));
    server.enable_workflow_webhook(&actor, id).await.unwrap();
    let revision = server.workflow(&actor, id).await.unwrap().revision;

    server
        .manual_workflow_run(&actor, id, RequestId::new())
        .await
        .unwrap();
    let busy = server.workflow(&actor, id).await.unwrap();
    assert!(matches!(
        server.delete_workflow(&actor, id, busy.revision).await,
        Err(ServerError::Conflict)
    ));
    let run = busy.active_run.unwrap();
    server.cancel_workflow_run(&actor, id, run).await.unwrap();
    let idle = server.workflow(&actor, id).await.unwrap();
    assert!(idle.revision > revision);
    assert!(matches!(
        server.delete_workflow(&actor, id, revision).await,
        Err(ServerError::Conflict)
    ));
    assert!(matches!(
        server.delete_workflow(&stranger, id, idle.revision).await,
        Err(ServerError::NotFound)
    ));
    server
        .delete_workflow(&actor, id, idle.revision)
        .await
        .unwrap();
    assert!(matches!(
        server.workflow(&actor, id).await,
        Err(ServerError::NotFound)
    ));
    assert!(
        server
            .store
            .get("workflow_webhooks", &id.to_string())
            .await
            .unwrap()
            .is_none()
    );
}
