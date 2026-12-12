use axum::http::StatusCode;
use gatehouse_wire::{ActorId, CredentialSubject};
use mochiba_accounts::{ApiTokens as _, CreateUser, IssueToken, UserAccounts as _};
use mochiba_state::{Gatehouse, Principal};
use serde_json::{Value, json};

const ADMIN_TOKEN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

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
    let bearer = format!("Bearer {token}");
    let (status, _, body) = mochiba_testkit::send(
        mochiba_router::router(server.clone()),
        method,
        path,
        &[("authorization", &bearer)],
        body,
    )
    .await;
    (status, body)
}

/// A signed-in user without administrator rights.
async fn member(server: &Gatehouse, admin: &Principal) -> (Principal, String) {
    let user = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        profiles: std::collections::BTreeSet::new(),
        targets: std::collections::BTreeSet::new(),
    };
    server
        .create_user(
            admin,
            CreateUser {
                principal: user.clone(),
                username: format!("member-{}", user.actor_id.to_string().get(..8).unwrap()),
                password: None,
            },
        )
        .await
        .unwrap();
    let token = server
        .issue_token(
            admin,
            IssueToken {
                principal: user.clone(),
                expires_at: mochiba_state::now() + 600,
            },
        )
        .await
        .unwrap();
    (user, token)
}

fn revision(body: &Value) -> u64 {
    body["revision"].as_u64().unwrap()
}

/// Reads a record as the administrator and answers it with its revisioned delete path.
async fn read(server: &Gatehouse, path: &str) -> (Value, String) {
    let (status, body) = call(server, ADMIN_TOKEN, "GET", path).await;
    assert_eq!(status, StatusCode::OK, "{path}");
    let delete = format!("{path}?expected_revision={}", revision(&body));
    (body, delete)
}

#[tokio::test]
async fn deletes_follow_references_down_the_dependency_chain() {
    use StatusCode as S;
    let (_dir, server, admin, account) = crate::providers::fixture().await;
    let profile = format!("/api/v1/profiles/{}", account.allowed_profiles[0]);
    let (_, member_token) = member(&server, &admin).await;
    let account_get = "/api/v1/provider-accounts/account-one";
    let credential_get = "/api/v1/credentials/key-one";

    let (provider_body, provider) = read(&server, "/api/v1/providers/anthropic").await;
    assert_eq!(provider_body["value"]["is_destination_locked"], true);
    let member_read = call(&server, &member_token, "GET", "/api/v1/providers/anthropic").await;
    assert_eq!(member_read.0, S::FORBIDDEN);
    let (profile_body, profile_delete) = read(&server, &profile).await;
    assert_eq!(
        profile_body["value"]["id"],
        account.allowed_profiles[0].to_string()
    );
    let (account_body, account_delete) = read(&server, account_get).await;
    assert_eq!(account_body["value"]["credential_id"], "key-one");
    let (_, credential) = read(&server, credential_get).await;
    let (status, body) = call(&server, ADMIN_TOKEN, "DELETE", account_get).await;
    assert_eq!(
        status,
        S::BAD_REQUEST,
        "a delete without a revision is refused"
    );
    assert!(body["error"].is_string());

    let stale = format!("{account_get}?expected_revision=99");
    // The account depends on the credential, provider and profile; the credential on the provider.
    let steps = [
        (ADMIN_TOKEN, "DELETE", provider.as_str(), S::CONFLICT),
        (ADMIN_TOKEN, "DELETE", &profile_delete, S::CONFLICT),
        (ADMIN_TOKEN, "DELETE", &credential, S::CONFLICT),
        (&member_token, "DELETE", &account_delete, S::FORBIDDEN),
        (ADMIN_TOKEN, "DELETE", &stale, S::CONFLICT),
        (ADMIN_TOKEN, "DELETE", &account_delete, S::NO_CONTENT),
        (ADMIN_TOKEN, "DELETE", &account_delete, S::NOT_FOUND),
        (ADMIN_TOKEN, "GET", account_get, S::NOT_FOUND),
        // The credential depends on its provider; its allow-list of profiles holds nothing.
        (ADMIN_TOKEN, "DELETE", &provider, S::CONFLICT),
        (ADMIN_TOKEN, "DELETE", &profile_delete, S::NO_CONTENT),
        (ADMIN_TOKEN, "GET", &profile, S::NOT_FOUND),
        (ADMIN_TOKEN, "DELETE", &credential, S::NO_CONTENT),
        (ADMIN_TOKEN, "GET", credential_get, S::NOT_FOUND),
        (ADMIN_TOKEN, "DELETE", &provider, S::NO_CONTENT),
    ];
    for (token, method, path, expected) in steps {
        let status = call(&server, token, method, path).await.0;
        assert_eq!(status, expected, "{method} {path}");
    }
    let sealed = server.store.get("credentials", "key-one").await.unwrap();
    assert!(sealed.is_none(), "the sealed value is gone with the record");
}

#[tokio::test]
async fn profile_put_answers_the_stored_record() {
    let (_dir, server, _admin, _) = crate::providers::fixture().await;
    let profile = mochiba_testkit::profile();
    let path = format!("/api/v1/profiles/{}", profile.id);
    let request = json!({"expected_revision": null, "value": profile});
    let (status, body) = call_with(&server, ADMIN_TOKEN, "PUT", &path, request).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["revision"], 1);
    assert_eq!(body["value"]["id"], profile.id.to_string());
    let (_, read) = call(&server, ADMIN_TOKEN, "GET", &path).await;
    assert_eq!(read, body);
}

#[tokio::test]
async fn a_granted_team_is_deleted_and_its_grant_stays_as_a_permission() {
    let (_dir, server, admin, _) = crate::providers::fixture().await;
    let team = json!({"id": "ops", "name": "Ops", "members": [admin.actor_id], "is_active": true});
    let (status, created) =
        call_with(&server, ADMIN_TOKEN, "POST", "/api/v1/teams", team.clone()).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let (_, read) = call(&server, ADMIN_TOKEN, "GET", "/api/v1/teams/ops").await;
    assert_eq!(read["team"]["id"], "ops");
    let vault = server.vault().unwrap();
    let access = mochiba_providers::access(&admin);
    let record = vault.get(access, "key-one").await.unwrap();
    let grant = gatehouse_vault::UseGrant {
        subject: CredentialSubject::Team("ops".into()),
        is_active: true,
        expires_at_unix_seconds: None,
    };
    vault
        .grant(access, "key-one", grant.clone(), record.revision)
        .await
        .unwrap();

    let path = format!("/api/v1/teams/ops?expected_revision={}", revision(&read));
    assert_eq!(
        call(&server, ADMIN_TOKEN, "DELETE", &path).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        call(&server, ADMIN_TOKEN, "DELETE", &path).await.0,
        StatusCode::NOT_FOUND
    );
    let (_, grants) = call(
        &server,
        ADMIN_TOKEN,
        "GET",
        "/api/v1/credentials/key-one/grants",
    )
    .await;
    assert!(
        grants.to_string().contains("\"ops\""),
        "the grant is left in place: {grants}"
    );
    let (status, _) = call_with(&server, ADMIN_TOKEN, "POST", "/api/v1/teams", team).await;
    assert_eq!(status, StatusCode::OK, "the id can be created again");
}

#[tokio::test]
async fn oidc_links_are_idempotent_and_never_move() {
    let (_dir, server, admin, _) = crate::providers::fixture().await;
    let (user, member_token) = member(&server, &admin).await;
    let query = "issuer=https%3A%2F%2Fid.example.invalid&subject=subject-1";
    let link = |user_id: ActorId| json!({"issuer": "https://id.example.invalid", "subject": "subject-1", "user_id": user_id});
    for _ in 0..2 {
        let (status, body) = call_with(
            &server,
            ADMIN_TOKEN,
            "PUT",
            "/api/v1/oidc/links",
            link(user.actor_id),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, link(user.actor_id));
    }
    let (status, _) = call_with(
        &server,
        ADMIN_TOKEN,
        "PUT",
        "/api/v1/oidc/links",
        link(admin.actor_id),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let path = format!("/api/v1/oidc/links?{query}");
    assert_eq!(
        call(&server, &member_token, "GET", &path).await.0,
        StatusCode::FORBIDDEN
    );
    let (status, body) = call(&server, ADMIN_TOKEN, "GET", &path).await;
    assert_eq!((status, body), (StatusCode::OK, link(user.actor_id)));
    assert_eq!(
        call(&server, &member_token, "DELETE", &path).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(&server, ADMIN_TOKEN, "DELETE", &path).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        call(&server, ADMIN_TOKEN, "GET", &path).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(&server, ADMIN_TOKEN, "DELETE", &path).await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn malformed_bodies_answer_the_json_error_shape() {
    let (_dir, server, _admin, _) = crate::providers::fixture().await;
    let request = json!({"expected_revision": null, "value": {"id": "x"}, "extra": true});
    let (status, body) =
        call_with(&server, ADMIN_TOKEN, "PUT", "/api/v1/providers/x", request).await;
    assert!(status.is_client_error(), "{status}");
    assert!(
        body["error"].as_str().is_some_and(|text| !text.is_empty()),
        "{body}"
    );
}

#[tokio::test]
async fn a_live_session_pins_its_account_and_profile() {
    use mochiba_removal::ConfigRemoval as _;
    let (_dir, server, admin, account) = crate::providers::fixture().await;
    crate::providers::start_session(&server, &admin, &account).await;
    let stored = server
        .store
        .get("provider_accounts", &account.id)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        server
            .delete_provider_account(&admin, &account.id, stored.revision)
            .await,
        Err(mochiba_state::ServerError::Conflict)
    ));
}

#[tokio::test]
async fn a_workspace_allows_a_deleted_profile_and_a_placed_one_stays() {
    use mochiba_sessions::SessionPolicy as _;
    use mochiba_workspaces::WorkspaceService as _;
    let (_dir, server, admin, _) = crate::providers::fixture().await;
    let profile = mochiba_testkit::profile();
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();
    let workspace = crate::workspaces::definition(admin.actor_id, profile.id);
    server
        .put_workspace(&admin, None, workspace.clone())
        .await
        .unwrap();
    let profile_path = format!("/api/v1/profiles/{}?expected_revision=1", profile.id);
    // The workspace's allow-list holds nothing: the profile goes, the entry stays readable.
    assert_eq!(
        call(&server, ADMIN_TOKEN, "DELETE", &profile_path).await.0,
        StatusCode::NO_CONTENT
    );
    let read = format!("/api/v1/workspaces/{}", workspace.id);
    let (status, stored) = call(&server, ADMIN_TOKEN, "GET", &read).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(stored["value"]["allowed_profiles"], json!([profile.id]));

    let path = format!("/api/v1/workspaces/{}?expected_revision=1", workspace.id);
    server
        .save(
            "workspace_placements",
            &workspace.id,
            None,
            &json!({"placed": true}),
        )
        .await
        .unwrap();
    assert_eq!(
        call(&server, ADMIN_TOKEN, "DELETE", &path).await.0,
        StatusCode::CONFLICT
    );
    let placement = server
        .store
        .get("workspace_placements", &workspace.id)
        .await
        .unwrap()
        .unwrap();
    server
        .store
        .apply(vec![gatehouse_store::Change {
            kind: "workspace_placements".into(),
            id: workspace.id.clone(),
            expected_revision: Some(placement.revision),
            value: None,
        }])
        .await
        .unwrap();
    assert_eq!(
        call(&server, ADMIN_TOKEN, "DELETE", &path).await.0,
        StatusCode::NO_CONTENT
    );
}

#[tokio::test]
async fn user_writes_answer_the_stored_account() {
    let (_dir, server, _admin, _) = crate::providers::fixture().await;
    let id = ActorId::new();
    let principal = json!({"actor_id": id, "is_admin": false, "profiles": [], "targets": []});
    let create = json!({"principal": principal, "username": "service-one", "password": null});
    let (status, created) = call_with(&server, ADMIN_TOKEN, "POST", "/api/v1/users", create).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        (
            created["revision"].as_u64(),
            created["has_password"].as_bool()
        ),
        (Some(1), Some(false))
    );
    let update = json!({"expected_revision": 1, "principal": principal, "enabled": false});
    let path = format!("/api/v1/users/{id}");
    let (status, updated) = call_with(&server, ADMIN_TOKEN, "PUT", &path, update).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        (updated["revision"].as_u64(), updated["enabled"].as_bool()),
        (Some(2), Some(false))
    );
    assert_eq!(call(&server, ADMIN_TOKEN, "GET", &path).await.1, updated);
}

#[tokio::test]
async fn a_disabled_account_is_found_by_username_and_its_name_stays_taken() {
    let (_dir, server, admin, _) = crate::providers::fixture().await;
    let (_, member_token) = member(&server, &admin).await;
    let id = ActorId::new();
    let principal = json!({"actor_id": id, "is_admin": false, "profiles": [], "targets": []});
    let create = json!({"principal": principal, "username": "terraform", "password": null});
    call_with(&server, ADMIN_TOKEN, "POST", "/api/v1/users", create).await;
    let disable = json!({"expected_revision": 1, "principal": principal, "enabled": false});
    let path = format!("/api/v1/users/{id}");
    call_with(&server, ADMIN_TOKEN, "PUT", &path, disable).await;

    let lookup = "/api/v1/users?username=terraform";
    let (status, found) = call(&server, ADMIN_TOKEN, "GET", lookup).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        (found["id"].as_str(), found["enabled"].as_bool()),
        (Some(&*id.to_string()), Some(false))
    );
    assert_eq!(found, call(&server, ADMIN_TOKEN, "GET", &path).await.1);
    let absent = call(&server, ADMIN_TOKEN, "GET", "/api/v1/users?username=nobody").await;
    assert_eq!(absent.0, StatusCode::NOT_FOUND);
    let invalid = call(&server, ADMIN_TOKEN, "GET", "/api/v1/users?username=a%20b").await;
    assert_eq!(invalid.0, StatusCode::BAD_REQUEST);
    assert_eq!(
        call(&server, &member_token, "GET", lookup).await.0,
        StatusCode::FORBIDDEN
    );

    let other =
        json!({"actor_id": ActorId::new(), "is_admin": false, "profiles": [], "targets": []});
    let again = json!({"principal": other, "username": "terraform", "password": null});
    let (status, body) = call_with(&server, ADMIN_TOKEN, "POST", "/api/v1/users", again).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::CONFLICT, Some("username is taken"))
    );
}

#[tokio::test]
async fn value_version_moves_only_when_the_value_is_written() {
    let (_dir, server, _admin, _) = crate::providers::fixture().await;
    let path = "/api/v1/credentials/key-one";
    let (_, before) = call(&server, ADMIN_TOKEN, "GET", path).await;
    assert_eq!(
        (
            before["value_version"].as_u64(),
            before["value_origin"].as_str()
        ),
        (Some(1), Some("api"))
    );
    let mut metadata = before["metadata"].clone();
    metadata["label"] = json!("Renamed");
    let edit = json!({"expected_revision": revision(&before), "value": metadata});
    let (status, edited) = call_with(
        &server,
        ADMIN_TOKEN,
        "PUT",
        &format!("{path}/metadata"),
        edit,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{edited}");
    let toggle = json!({"expected_revision": revision(&edited), "value": false});
    let (status, toggled) = call_with(
        &server,
        ADMIN_TOKEN,
        "POST",
        &format!("{path}/active"),
        toggle,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{toggled}");
    assert!(toggled["version"].as_u64() > before["version"].as_u64());
    for record in [&edited, &toggled] {
        assert_eq!(record["value_version"], 1, "{record}");
    }

    metadata["is_active"] = json!(true);
    let write = json!({"expected_revision": revision(&toggled), "metadata": metadata, "value": "rotated-secret"});
    let (status, written) = call_with(&server, ADMIN_TOKEN, "PUT", path, write).await;
    assert_eq!(status, StatusCode::OK, "{written}");
    assert_eq!(
        (
            written["value_version"].as_u64(),
            written["value_origin"].as_str()
        ),
        (Some(2), Some("api"))
    );
    let (_, listed) = call(&server, ADMIN_TOKEN, "GET", "/api/v1/credentials").await;
    let listed = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["metadata"]["id"] == "key-one")
        .unwrap()
        .clone();
    assert_eq!(listed["value_version"], 2);
    assert_eq!(
        (
            written["api_value_version"].as_u64(),
            edited["api_value_version"].as_u64()
        ),
        (Some(2), Some(1))
    );
}

#[tokio::test]
async fn ids_the_store_cannot_key_are_refused_as_invalid() {
    let (_dir, server, _admin, _) = crate::providers::fixture().await;
    for id in ["_team", "-team"] {
        let team = json!({"id": id, "name": "Team", "members": [], "is_active": true});
        let (status, body) = call_with(&server, ADMIN_TOKEN, "POST", "/api/v1/teams", team).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{id}: {body}");
        let path = format!("/api/v1/profiles/{id}");
        assert_eq!(
            call(&server, ADMIN_TOKEN, "GET", &path).await.0,
            StatusCode::BAD_REQUEST
        );
    }
    // The archive key of a rate card adds 21 bytes, so the longest id stays writable and deletable.
    let rates = json!([{"category": "input", "micro_units_per_token": 1000}]);
    let card = json!({"revision": "v1", "unit": "USD", "rates": rates});
    let longest = "r".repeat(107);
    let write = json!({"expected_revision": null, "value": card});
    let path = format!("/api/v1/ratecards/{}", "r".repeat(108));
    assert_eq!(
        call_with(&server, ADMIN_TOKEN, "PUT", &path, write.clone())
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    let path = format!("/api/v1/ratecards/{longest}");
    assert_eq!(
        call_with(&server, ADMIN_TOKEN, "PUT", &path, write).await.0,
        StatusCode::OK
    );
    let update =
        json!({"expected_revision": 1, "value": {"revision": "v2", "unit": "USD", "rates": rates}});
    assert_eq!(
        call_with(&server, ADMIN_TOKEN, "PUT", &path, update)
            .await
            .0,
        StatusCode::OK
    );
    let delete = format!("{path}?expected_revision=2");
    assert_eq!(
        call(&server, ADMIN_TOKEN, "DELETE", &delete).await.0,
        StatusCode::NO_CONTENT
    );
}

#[tokio::test]
async fn a_metadata_edit_ends_sessions_it_no_longer_authorizes() {
    use mochiba_sessions::SessionPolicy as _;
    let (_dir, server, admin, account) = crate::providers::fixture().await;
    crate::providers::start_session(&server, &admin, &account).await;
    let page = server.store.list_page("sessions", None, 10).await.unwrap();
    let session = page.documents[0].clone();
    let other = mochiba_testkit::profile();
    server
        .put_profile(&admin, None, other.clone())
        .await
        .unwrap();

    let path = "/api/v1/credentials/key-one";
    let (_, before) = call(&server, ADMIN_TOKEN, "GET", path).await;
    let mut metadata = before["metadata"].clone();
    metadata["allowed_profiles"] = json!([other.id]);
    let edit = json!({"expected_revision": revision(&before), "value": metadata});
    let (status, body) = call_with(
        &server,
        ADMIN_TOKEN,
        "PUT",
        &format!("{path}/metadata"),
        edit,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let after = server
        .store
        .get("sessions", &session.id)
        .await
        .unwrap()
        .unwrap();
    assert_ne!(
        after.value["status"], session.value["status"],
        "the session lost its credential"
    );
}

#[tokio::test]
async fn a_tunnel_that_allows_a_profile_naming_it_is_created_in_one_pass_and_deleted_after() {
    let (_dir, server, _admin, _) = crate::providers::fixture().await;
    let policy = crate::networking::definition();
    let write = json!({"expected_revision": null, "value": policy});
    let status = call_with(
        &server,
        ADMIN_TOKEN,
        "PUT",
        "/api/v1/network/policies/public-api",
        write,
    )
    .await
    .0;
    assert_eq!(status, StatusCode::OK);
    // The tunnel allows a profile that does not exist yet; the profile then names the tunnel.
    let mut profile = mochiba_testkit::profile();
    let tunnel = json!({"expected_revision": null, "value": crate::networking::tunnel(profile.id)});
    let (status, body) = call_with(
        &server,
        ADMIN_TOKEN,
        "PUT",
        "/api/v1/network/tunnels/api",
        tunnel,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    profile.runtime.network = gatehouse_wire::NetworkAccess::Policy {
        id: "public-api".into(),
        revision: 1,
    };
    profile.tunnel_ids.insert("api".into());
    let path = format!("/api/v1/profiles/{}", profile.id);
    let write = json!({"expected_revision": null, "value": profile});
    let (status, body) = call_with(&server, ADMIN_TOKEN, "PUT", &path, write).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let tunnel_delete = json!({"expected_revision": 1});
    let wrong_order = call_with(
        &server,
        ADMIN_TOKEN,
        "DELETE",
        "/api/v1/network/tunnels/api",
        tunnel_delete.clone(),
    )
    .await;
    assert_eq!(
        wrong_order.0,
        StatusCode::CONFLICT,
        "the profile depends on the tunnel"
    );
    let profile_delete = format!("{path}?expected_revision=1");
    assert_eq!(
        call(&server, ADMIN_TOKEN, "DELETE", &profile_delete)
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    let (status, _) = call_with(
        &server,
        ADMIN_TOKEN,
        "DELETE",
        "/api/v1/network/tunnels/api",
        tunnel_delete,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the tunnel's allow-list does not hold the profile"
    );
}

#[tokio::test]
async fn a_credential_that_allows_a_profile_binding_it_is_created_in_one_pass_and_deleted_after() {
    let (_dir, server, admin, _) = crate::providers::fixture().await;
    let mut profile = mochiba_testkit::profile();
    let metadata = gatehouse_vault::CredentialMetadata {
        git: None,
        ai: None,
        id: "deploy-token".into(),
        label: "Deploy token".into(),
        owner: gatehouse_wire::CredentialOwner::User(admin.actor_id),
        is_active: true,
        allowed_profiles: vec![profile.id],
        allowed_harnesses: vec![gatehouse_wire::HarnessKind::Claude],
        allowed_environment_names: vec!["DEPLOY_TOKEN".into()],
        allowed_deliveries: vec![gatehouse_vault::Delivery {
            purpose: gatehouse_wire::CredentialPurpose::HarnessEnvironment,
            recipient: "harness".into(),
        }],
    };
    let write =
        json!({"expected_revision": null, "metadata": metadata, "value": "deploy-secret-value"});
    let credential = "/api/v1/credentials/deploy-token";
    let (status, body) = call_with(&server, ADMIN_TOKEN, "PUT", credential, write).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a credential may allow a profile not yet created: {body}"
    );
    profile
        .secret_bindings
        .push(gatehouse_wire::ProfileSecretBinding {
            credential_id: "deploy-token".into(),
            environment_name: "DEPLOY_TOKEN".into(),
            harnesses: [gatehouse_wire::HarnessKind::Claude].into(),
            delivery: gatehouse_wire::CredentialDeliveryMode::default(),
            credential_slot: None,
        });
    let path = format!("/api/v1/profiles/{}", profile.id);
    let write = json!({"expected_revision": null, "value": profile});
    let (status, body) = call_with(&server, ADMIN_TOKEN, "PUT", &path, write).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (_, record) = call(&server, ADMIN_TOKEN, "GET", credential).await;
    let credential_delete = format!("{credential}?expected_revision={}", revision(&record));
    let wrong_order = call(&server, ADMIN_TOKEN, "DELETE", &credential_delete)
        .await
        .0;
    assert_eq!(
        wrong_order,
        StatusCode::CONFLICT,
        "the profile's binding depends on the credential"
    );
    let profile_delete = format!("{path}?expected_revision=1");
    assert_eq!(
        call(&server, ADMIN_TOKEN, "DELETE", &profile_delete)
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        call(&server, ADMIN_TOKEN, "DELETE", &credential_delete)
            .await
            .0,
        StatusCode::NO_CONTENT
    );
}
