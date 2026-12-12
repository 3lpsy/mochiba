use crate::support::{Fixture, receive, report_success};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use gatehouse_vault::{Access, CredentialMetadata, Delivery, LeaseRequest, Team, UseGrant};
use gatehouse_wire::{
    ActorId, ApprovalPolicy, CommandId, CredentialAuditAction, CredentialAuditPage,
    CredentialOwner, CredentialPurpose, CredentialSubject, HarnessCommand, HarnessKind,
    HarnessOptions, SessionId, StartSessionEnvelope, StartSessionRequest,
};
use http_body_util::BodyExt;
use mochiba_accounts::{ApiTokens as _, CreateUser, IssueToken, UserAccounts as _};
use mochiba_sessions::SessionAdmission as _;
use mochiba_state::{Principal, Revision};
use orch_control::ServerMessage;
use orch_runtime::SecretString;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use tower::ServiceExt;

struct RevocationHarness {
    fixture: Fixture,
    user: Principal,
    admin_token: String,
    user_token: String,
}

impl RevocationHarness {
    async fn new() -> Self {
        let fixture = Fixture::new().await;
        let user = Principal {
            actor_id: ActorId::new(),
            is_admin: false,
            profiles: [fixture.profile.id].into(),
            targets: ["local".into()].into(),
        };
        fixture
            .server
            .create_user(
                &fixture.admin,
                CreateUser {
                    principal: user.clone(),
                    username: "member".into(),
                    password: Some("member-test-passphrase".into()),
                },
            )
            .await
            .unwrap();
        let admin_token = fixture
            .server
            .issue_token(
                &fixture.admin,
                IssueToken {
                    principal: fixture.admin.clone(),
                    expires_at: mochiba_state::now() + 3600,
                },
            )
            .await
            .unwrap();
        let user_token = fixture
            .server
            .issue_token(
                &user,
                IssueToken {
                    principal: user.clone(),
                    expires_at: mochiba_state::now() + 3600,
                },
            )
            .await
            .unwrap();
        Self {
            fixture,
            user,
            admin_token,
            user_token,
        }
    }

    async fn http(&self, token: &str, method: &str, uri: &str, body: Value) -> (StatusCode, Value) {
        let router = mochiba_router::router(self.fixture.server.clone());
        let bytes = if body.is_null() {
            Body::empty()
        } else {
            Body::from(body.to_string())
        };
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header("authorization", format!("Bearer {token}"));
        if !body.is_null() {
            builder = builder.header("content-type", "application/json");
        }
        let response = router.oneshot(builder.body(bytes).unwrap()).await.unwrap();
        let status = response.status();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json = serde_json::from_slice(&body).unwrap_or(Value::Null);
        (status, json)
    }

    async fn create_server_credential(&self, id: &str, secret: &str) -> u64 {
        let record = self
            .fixture
            .vault
            .put(
                Access {
                    actor_id: self.fixture.admin.actor_id,
                    is_admin: true,
                },
                CredentialMetadata {
                    git: None,
                    ai: None,
                    id: id.into(),
                    label: format!("Shared {id}"),
                    owner: CredentialOwner::Server,
                    is_active: true,
                    allowed_profiles: vec![self.fixture.profile.id],
                    allowed_harnesses: vec![HarnessKind::Claude],
                    allowed_environment_names: vec!["SHARED_TOKEN".into()],
                    allowed_deliveries: vec![Delivery {
                        purpose: CredentialPurpose::HarnessEnvironment,
                        recipient: "harness".into(),
                    }],
                },
                SecretString::new(secret),
                None,
            )
            .await
            .unwrap();
        record.revision
    }

    async fn start_user_session(
        &self,
        machine_id: &str,
        credential_id: &str,
    ) -> (SessionId, StartSessionEnvelope) {
        let session_id = SessionId::new();
        let envelope = StartSessionEnvelope {
            actor_id: self.user.actor_id,
            idempotency_key: CommandId::new(),
            request: StartSessionRequest {
                session_id,
                owner_id: self.user.actor_id,
                profile_id: self.fixture.profile.id,
                harness: HarnessKind::Claude,
                workspace: "/workspace/team-project".into(),
                execution: self.fixture.profile.execution.clone(),
                options: HarnessOptions {
                    approval_policy: ApprovalPolicy::Untrusted,
                    ..HarnessOptions::default()
                },
                assets: vec![],
                allowed_actions: self.fixture.profile.allowed_actions.clone(),
            },
        };
        let request = LeaseRequest {
            credential_id: credential_id.into(),
            session_id,
            environment_name: "SHARED_TOKEN".into(),
            purpose: CredentialPurpose::HarnessEnvironment,
            recipient: "harness".into(),
            ttl_seconds: 300,
        };
        self.fixture
            .server
            .start_with_credentials(&self.user, machine_id, envelope.clone(), vec![request])
            .await
            .unwrap();
        (session_id, envelope)
    }

    async fn create_queued_session(
        &self,
        machine_id: &str,
        credential_id: &str,
    ) -> (SessionId, gatehouse_wire::CredentialLease) {
        let queued_id = SessionId::new();
        let queued_request = LeaseRequest {
            credential_id: credential_id.into(),
            session_id: queued_id,
            environment_name: "SHARED_TOKEN".into(),
            purpose: CredentialPurpose::HarnessEnvironment,
            recipient: "harness".into(),
            ttl_seconds: 300,
        };
        let queued_session = mochiba_state::SessionRecord {
            id: queued_id,
            owner_id: self.user.actor_id,
            machine_id: machine_id.into(),
            start: StartSessionEnvelope {
                actor_id: self.user.actor_id,
                idempotency_key: CommandId::new(),
                request: StartSessionRequest {
                    session_id: queued_id,
                    owner_id: self.user.actor_id,
                    profile_id: self.fixture.profile.id,
                    harness: HarnessKind::Claude,
                    workspace: "/workspace/queued".into(),
                    execution: self.fixture.profile.execution.clone(),
                    options: HarnessOptions {
                        approval_policy: ApprovalPolicy::Untrusted,
                        ..HarnessOptions::default()
                    },
                    assets: vec![],
                    allowed_actions: self.fixture.profile.allowed_actions.clone(),
                },
            },
            status: "preparing".into(),
            failure_reason: None,
            last_sequence: 0,
            last_worker_sequence: None,
            credential_requests: vec![queued_request.clone()],
            profile_credential_requests: vec![],
            remote_assets: vec![],
            remote_asset_credential_requests: vec![],
            external_mcp_servers: vec![],
            external_mcp_credential_requests: vec![],
            inline_catalog_asset_count: 0,
            started_runtime_epoch: None,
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
        self.fixture
            .server
            .save("sessions", &queued_id.to_string(), None, &queued_session)
            .await
            .unwrap();
        let queued_lease = self
            .fixture
            .vault
            .lease(
                Access {
                    actor_id: self.user.actor_id,
                    is_admin: false,
                },
                queued_request,
            )
            .await
            .unwrap();
        (queued_id, queued_lease)
    }

    async fn create_team(&self, id: &str, name: &str) -> gatehouse_vault::TeamRecord {
        self.fixture
            .vault
            .create_team(
                Access {
                    actor_id: self.fixture.admin.actor_id,
                    is_admin: true,
                },
                Team {
                    id: id.into(),
                    name: name.into(),
                    members: BTreeSet::from([self.user.actor_id]),
                    is_active: true,
                },
            )
            .await
            .unwrap()
    }

    async fn set_grant(
        &self,
        credential_id: &str,
        revision: u64,
        subject: CredentialSubject,
        is_active: bool,
    ) -> u64 {
        let (status, body) = self
            .http(
                &self.admin_token,
                "POST",
                &format!("/api/v1/credentials/{credential_id}/grants"),
                json!(Revision {
                    expected_revision: Some(revision),
                    value: UseGrant {
                        subject,
                        is_active,
                        expires_at_unix_seconds: None,
                    },
                }),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        body["revision"].as_u64().unwrap()
    }

    async fn wait_for_ack(&self, machine_id: &str, expected: u64) {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while self
                .fixture
                .machine(machine_id)
                .await
                .acknowledged_assignment
                < expected
            {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("timed out waiting for assignment acknowledgement");
    }

    async fn wait_for_status(&self, session_id: SessionId, expected: &str) {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while self.session_status(session_id).await != expected {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("timed out waiting for session status transition");
    }

    async fn session_status(&self, session_id: SessionId) -> String {
        self.fixture
            .server
            .session(&self.user, &session_id.to_string())
            .await
            .unwrap()
            .value
            .status
    }

    async fn assert_revocation_audit(&self, session_id: SessionId, secret: &str) {
        let (denied_status, _) = self
            .http(
                &self.user_token,
                "GET",
                "/api/v1/audit/credentials",
                Value::Null,
            )
            .await;
        assert_eq!(denied_status, StatusCode::FORBIDDEN);

        let (ok_status, audit_json) = self
            .http(
                &self.admin_token,
                "GET",
                "/api/v1/audit/credentials?limit=50",
                Value::Null,
            )
            .await;
        assert_eq!(ok_status, StatusCode::OK);
        assert!(!audit_json.to_string().contains(secret));
        let page: CredentialAuditPage = serde_json::from_value(audit_json).unwrap();
        assert!(page.items.iter().any(|row| {
            row.action == CredentialAuditAction::SessionRevoked
                && row.session_id == Some(session_id)
                && row.actor_user_id == self.fixture.admin.actor_id
        }));
        assert!(page.items.iter().any(|row| {
            row.action == CredentialAuditAction::LeaseRevoked && row.session_id == Some(session_id)
        }));
        assert!(page.items.iter().any(|row| {
            row.action == CredentialAuditAction::LeaseRedeemed
                && row.grant_id.as_deref() == Some("shared-api:team:team-beta")
        }));
    }
}

#[tokio::test]
async fn alternate_valid_grant_preserves_running_session_until_last_grant_removed() {
    let harness = RevocationHarness::new().await;
    let runner = harness.fixture.enroll("runner-alt").await;
    let mut connection = runner.connect(0).await;
    let secret = "super-secret-shared-api-key-001";
    let cred_rev = harness.create_server_credential("shared-api", secret).await;
    let team_a = harness.create_team("team-alpha", "Team Alpha").await;
    let team_b = harness.create_team("team-beta", "Team Beta").await;
    let cred_rev = harness
        .set_grant(
            "shared-api",
            cred_rev,
            CredentialSubject::Team(team_a.team.id.clone()),
            true,
        )
        .await;
    let cred_rev = harness
        .set_grant(
            "shared-api",
            cred_rev,
            CredentialSubject::Team(team_b.team.id.clone()),
            true,
        )
        .await;

    let (session_id, _) = harness.start_user_session(&runner.id, "shared-api").await;
    let Some(ServerMessage::Start {
        sequence,
        credentials,
        ..
    }) = receive(connection.as_mut()).await.unwrap()
    else {
        panic!("expected start assignment");
    };
    let lease = credentials[0].clone();
    report_success(connection.as_mut(), sequence).await;
    harness.wait_for_ack(&runner.id, sequence).await;

    // Remove user from Team Alpha: Team Beta still grants valid access.
    let (status, _) = harness
        .http(
            &harness.admin_token,
            "PUT",
            "/api/v1/teams/team-alpha/members",
            json!(Revision {
                expected_revision: Some(team_a.revision),
                value: BTreeSet::<ActorId>::new(),
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let session = harness
        .fixture
        .server
        .session(&harness.user, &session_id.to_string())
        .await
        .unwrap();
    assert_eq!(session.value.status, "starting");
    assert!(!session.value.revocation_pending);
    assert_eq!(
        runner
            .connector()
            .redeem(&lease)
            .await
            .unwrap()
            .expose_secret(),
        secret
    );

    // Revoke Team Beta's grant: no valid grant remains, so session stops and lease is revoked.
    harness
        .set_grant(
            "shared-api",
            cred_rev,
            CredentialSubject::Team(team_b.team.id),
            false,
        )
        .await;
    assert!(runner.connector().redeem(&lease).await.is_err());
    let Some(ServerMessage::Command {
        sequence: stop_seq,
        envelope,
        ..
    }) = receive(connection.as_mut()).await.unwrap()
    else {
        panic!("expected Terminate command after revoking last valid grant");
    };
    assert_eq!(envelope.session_id, session_id);
    assert_eq!(envelope.command, HarnessCommand::Terminate);
    assert_eq!(harness.session_status(session_id).await, "stopping");
    report_success(connection.as_mut(), stop_seq).await;
    harness.wait_for_status(session_id, "stopped").await;
    harness.assert_revocation_audit(session_id, secret).await;
}

#[tokio::test]
async fn disconnected_orchestrator_terminates_marked_session_on_reconnect() {
    let harness = RevocationHarness::new().await;
    let runner = harness.fixture.enroll("runner-offline").await;
    let mut connection = runner.connect(0).await;
    let cred_rev = harness
        .create_server_credential("offline-cred", "offline-secret-value")
        .await;
    let (status, body) = harness
        .http(
            &harness.admin_token,
            "POST",
            "/api/v1/credentials/offline-cred/grants",
            json!(Revision {
                expected_revision: Some(cred_rev),
                value: UseGrant {
                    subject: CredentialSubject::User(harness.user.actor_id),
                    is_active: true,
                    expires_at_unix_seconds: None,
                },
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let granted_rev = body["revision"].as_u64().unwrap();

    let (session_id, _) = harness.start_user_session(&runner.id, "offline-cred").await;
    let Some(ServerMessage::Start {
        sequence,
        credentials,
        ..
    }) = receive(connection.as_mut()).await.unwrap()
    else {
        panic!("expected start assignment");
    };
    let lease = credentials[0].clone();
    report_success(connection.as_mut(), sequence).await;
    harness.wait_for_ack(&runner.id, sequence).await;

    // Disconnect orchestrator and wait for server connection registry cleanup.
    drop(connection);
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while harness
            .fixture
            .server
            .connections
            .lock()
            .await
            .contains_key(&runner.id)
        {
            tokio::time::sleep(std::time::Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap();

    // Retire credential while orchestrator is offline.
    let (status, _) = harness
        .http(
            &harness.admin_token,
            "POST",
            "/api/v1/credentials/offline-cred/active",
            json!(Revision {
                expected_revision: Some(granted_rev),
                value: false,
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    // Session is marked for revocation on reconnect and leases cannot be redeemed.
    let pending = harness
        .fixture
        .server
        .session(&harness.user, &session_id.to_string())
        .await
        .unwrap();
    assert!(pending.value.revocation_pending);
    assert!(runner.connector().redeem(&lease).await.is_err());

    // Reconnect under the same epoch: Terminate is delivered immediately.
    let mut reconnected = runner.connect(sequence).await;
    let Some(ServerMessage::Command {
        sequence: stop_seq,
        envelope,
        ..
    }) = receive(reconnected.as_mut()).await.unwrap()
    else {
        panic!("expected immediate Terminate command upon reconnect");
    };
    assert_eq!(envelope.session_id, session_id);
    assert_eq!(envelope.command, HarnessCommand::Terminate);
    report_success(reconnected.as_mut(), stop_seq).await;
    harness.wait_for_status(session_id, "stopped").await;
    let stopped = harness
        .fixture
        .server
        .session(&harness.user, &session_id.to_string())
        .await
        .unwrap();
    assert_eq!(stopped.value.status, "stopped");
    assert!(!stopped.value.revocation_pending);
}

#[tokio::test]
async fn disabling_user_cancels_queued_and_stops_running_sessions() {
    let harness = RevocationHarness::new().await;
    let live_runner = harness.fixture.enroll("runner-live").await;
    let queued_runner = harness.fixture.enroll("runner-queued").await;
    let mut live_connection = live_runner.connect(0).await;
    let cred_rev = harness
        .create_server_credential("user-cred", "user-secret-value")
        .await;
    let (status, _) = harness
        .http(
            &harness.admin_token,
            "POST",
            "/api/v1/credentials/user-cred/grants",
            json!(Revision {
                expected_revision: Some(cred_rev),
                value: UseGrant {
                    subject: CredentialSubject::User(harness.user.actor_id),
                    is_active: true,
                    expires_at_unix_seconds: None,
                },
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    // One running session on connected runner + one queued (preparing) session with an issued lease.
    let (running_id, _) = harness
        .start_user_session(&live_runner.id, "user-cred")
        .await;
    let Some(ServerMessage::Start {
        sequence,
        credentials,
        ..
    }) = receive(live_connection.as_mut()).await.unwrap()
    else {
        panic!("expected start assignment");
    };
    let live_lease = credentials[0].clone();
    report_success(live_connection.as_mut(), sequence).await;
    harness.wait_for_ack(&live_runner.id, sequence).await;

    let (queued_id, queued_lease) = harness
        .create_queued_session(&queued_runner.id, "user-cred")
        .await;

    // Disable the user via HTTP API.
    let (user_status, user_body) = harness
        .http(
            &harness.admin_token,
            "GET",
            &format!("/api/v1/users/{}", harness.user.actor_id),
            Value::Null,
        )
        .await;
    assert_eq!(user_status, StatusCode::OK);
    let user_rev = user_body["revision"].as_u64().unwrap();
    let (disable_status, _) = harness
        .http(
            &harness.admin_token,
            "PUT",
            &format!("/api/v1/users/{}", harness.user.actor_id),
            json!({
                "expected_revision": user_rev,
                "principal": harness.user,
                "enabled": false,
            }),
        )
        .await;
    assert_eq!(disable_status, StatusCode::OK);

    // Leases are revoked immediately.
    assert!(live_runner.connector().redeem(&live_lease).await.is_err());
    assert!(
        queued_runner
            .connector()
            .redeem(&queued_lease)
            .await
            .is_err()
    );

    // Running session receives Terminate.
    let Some(ServerMessage::Command { envelope, .. }) =
        receive(live_connection.as_mut()).await.unwrap()
    else {
        panic!("expected Terminate on disabled user's running session");
    };
    assert_eq!(envelope.session_id, running_id);
    assert_eq!(envelope.command, HarnessCommand::Terminate);

    // Queued session on never-connected runner is cancelled immediately.
    let (_, queued_record): (_, mochiba_state::SessionRecord) = harness
        .fixture
        .server
        .document("sessions", &queued_id.to_string())
        .await
        .unwrap();
    assert_eq!(queued_record.status, "stopped");
    assert!(!queued_record.revocation_pending);
    assert!(queued_record.revocation_reason.is_some());
}
