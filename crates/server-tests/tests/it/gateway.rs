use crate::support::{Fixture, event, expect_ack, receive, report_success};
use gatehouse_wire::{CommandEnvelope, CommandId, HarnessCommand, RequestId, TurnId};
use mochiba_enrollment::EnrollmentService as _;
use mochiba_session_commands::SessionCommands as _;
use mochiba_sessions::{SessionAdmission as _, SessionEvents as _, SessionPolicy as _};
use orch_control::{ClientMessage, ControlConnector, ServerMessage};

#[tokio::test]
async fn mtls_assignments_event_replay_and_persistent_connection_fencing() {
    let mut fixture = Fixture::new().await;
    let mut runner = fixture.enroll("runner").await;
    let mut original = runner.connect(0).await;
    let start = fixture.start();
    let session_id = start.request.session_id;
    fixture
        .server
        .start_session(&fixture.admin, &runner.id, start.clone())
        .await
        .unwrap();
    assert!(matches!(
        receive(original.as_mut()).await.unwrap(),
        Some(ServerMessage::Start { sequence: 1, .. })
    ));
    // Simulate a lost assignment result: client persisted success but server has not.
    let (endpoint, ca) = fixture.second_instance().await;
    runner.tls.endpoint = endpoint;
    runner.tls.server_ca_pem = ca;
    let mut current = runner.connect(1).await;
    assert!(matches!(
        receive(current.as_mut()).await.unwrap(),
        Some(ServerMessage::Start { sequence: 1, .. })
    ));
    let _ = original
        .send(ClientMessage::Event {
            sequence: 1,
            envelope: event(session_id, 1),
        })
        .await;
    assert!(receive(original.as_mut()).await.is_err());
    assert_eq!(fixture.machine(&runner.id).await.received_events, 0);
    report_success(current.as_mut(), 1).await;
    let first = event(session_id, 1);
    current
        .send(ClientMessage::Event {
            sequence: 1,
            envelope: first.clone(),
        })
        .await
        .unwrap();
    expect_ack(current.as_mut(), 1).await;
    drop(current);
    let mut current = runner.connect(1).await;
    current
        .send(ClientMessage::Event {
            sequence: 1,
            envelope: first.clone(),
        })
        .await
        .unwrap();
    expect_ack(current.as_mut(), 1).await;
    assert_eq!(
        fixture
            .server
            .session_events(&fixture.admin, &session_id.to_string(), 0)
            .await
            .unwrap(),
        vec![first]
    );
    let command = CommandEnvelope {
        command_id: CommandId::new(),
        session_id,
        actor_id: fixture.admin.actor_id,
        command: HarnessCommand::SendMessage {
            turn_id: TurnId::new(),
            text: "continue".into(),
        },
    };
    fixture
        .server
        .command(&fixture.admin, command.clone())
        .await
        .unwrap();
    assert!(
        matches!(receive(current.as_mut()).await.unwrap(),Some(ServerMessage::Command{sequence:2,envelope,..}) if envelope==command)
    );
    report_success(current.as_mut(), 2).await;
    current
        .send(ClientMessage::Event {
            sequence: 2,
            envelope: event(session_id, 2),
        })
        .await
        .unwrap();
    expect_ack(current.as_mut(), 2).await;
    fixture
        .server
        .revoke_machine(&fixture.admin, &runner.id)
        .await
        .unwrap();
    assert!(matches!(
        receive(current.as_mut()).await.unwrap(),
        Some(ServerMessage::Drain)
    ));
    assert!(runner.connector().connect(runner.hello(2)).await.is_err());
    assert_eq!(fixture.machine(&runner.id).await.received_events, 2);
}

#[tokio::test]
async fn certificate_binding_and_session_ownership_are_enforced() {
    let fixture = Fixture::new().await;
    let runner = fixture.enroll("first").await;
    let other = fixture.enroll("second").await;
    let mut impostor = runner.hello(0);
    if let ClientMessage::Hello { heartbeat, .. } = &mut impostor {
        heartbeat.orchestrator_id = other.id.clone();
    }
    assert!(runner.connector().connect(impostor).await.is_err());
    let mut first = runner.connect(0).await;
    let mut second = other.connect(0).await;
    let start = fixture.start();
    let id = start.request.session_id;
    fixture
        .server
        .start_session(&fixture.admin, &runner.id, start)
        .await
        .unwrap();
    assert!(matches!(
        receive(first.as_mut()).await.unwrap(),
        Some(ServerMessage::Start { .. })
    ));
    second
        .send(ClientMessage::Event {
            sequence: 1,
            envelope: event(id, 1),
        })
        .await
        .unwrap();
    assert!(receive(second.as_mut()).await.is_err());
    assert_eq!(fixture.machine(&other.id).await.received_events, 0);
    let events = fixture
        .server
        .session_events(&fixture.admin, &id.to_string(), 0)
        .await
        .unwrap();
    assert!(events.is_empty(), "not empty: {events:?}");
    let mut second = other.connect(0).await;
    report_success(second.as_mut(), 1).await;
    assert!(receive(second.as_mut()).await.is_err());
}

#[tokio::test]
async fn changed_runtime_epoch_requires_reconciliation_before_replaying_work() {
    let fixture = Fixture::new().await;
    let mut runner = fixture.enroll("runner").await;
    let mut connection = runner.connect(0).await;
    let start = fixture.start();
    let id = start.request.session_id;
    fixture
        .server
        .start_session(&fixture.admin, &runner.id, start)
        .await
        .unwrap();
    assert!(matches!(
        receive(connection.as_mut()).await.unwrap(),
        Some(ServerMessage::Start { .. })
    ));
    runner.epoch = RequestId::new();
    let mut restarted = runner.connect(0).await;
    assert!(matches!(
        receive(restarted.as_mut()).await.unwrap(),
        Some(ServerMessage::Drain)
    ));
    assert_eq!(
        fixture
            .server
            .session(&fixture.admin, &id.to_string())
            .await
            .unwrap()
            .value
            .status,
        "reconciliation_required"
    );
    assert!(fixture.machine(&runner.id).await.is_draining);
    assert!(receive(connection.as_mut()).await.is_err());
}

#[tokio::test]
async fn clean_epoch_restart_and_disabled_profile_stop_live_stream() {
    let fixture = Fixture::new().await;
    let mut runner = fixture.enroll("runner").await;
    drop(runner.connect(0).await);
    runner.epoch = RequestId::new();
    let mut connection = runner.connect(0).await;
    assert!(!fixture.machine(&runner.id).await.is_draining);
    let document = fixture
        .server
        .store
        .get("profiles", &fixture.profile.id.to_string())
        .await
        .unwrap()
        .unwrap();
    let mut profile = fixture.profile.clone();
    profile.enabled = false;
    fixture
        .server
        .put_profile(&fixture.admin, Some(document.revision), profile)
        .await
        .unwrap();
    assert!(receive(connection.as_mut()).await.is_err());
}

#[tokio::test]
async fn event_receipts_reject_changed_replay_and_status_cannot_move_backwards() {
    use gatehouse_wire::{HarnessEvent, SessionStatus};
    let fixture = Fixture::new().await;
    let runner = fixture.enroll("runner").await;
    let mut connection = runner.connect(0).await;
    let start = fixture.start();
    let id = start.request.session_id;
    fixture
        .server
        .start_session(&fixture.admin, &runner.id, start)
        .await
        .unwrap();
    assert!(matches!(
        receive(connection.as_mut()).await.unwrap(),
        Some(ServerMessage::Start { .. })
    ));
    let mut running = event(id, 1);
    running.event = HarnessEvent::Status {
        status: SessionStatus::Running,
    };
    connection
        .send(ClientMessage::Event {
            sequence: 1,
            envelope: running,
        })
        .await
        .unwrap();
    expect_ack(connection.as_mut(), 1).await;
    report_success(connection.as_mut(), 1).await;
    let mut completed = event(id, 2);
    completed.event = HarnessEvent::Status {
        status: SessionStatus::Completed,
    };
    connection
        .send(ClientMessage::Event {
            sequence: 2,
            envelope: completed,
        })
        .await
        .unwrap();
    expect_ack(connection.as_mut(), 2).await;
    let mut stale = event(id, 3);
    stale.event = HarnessEvent::Status {
        status: SessionStatus::Running,
    };
    connection
        .send(ClientMessage::Event {
            sequence: 3,
            envelope: stale,
        })
        .await
        .unwrap();
    expect_ack(connection.as_mut(), 3).await;
    assert_eq!(
        fixture
            .server
            .session(&fixture.admin, &id.to_string())
            .await
            .unwrap()
            .value
            .status,
        "completed"
    );
    connection
        .send(ClientMessage::Event {
            sequence: 1,
            envelope: event(id, 1),
        })
        .await
        .unwrap();
    assert!(receive(connection.as_mut()).await.is_err());
    assert_eq!(fixture.machine(&runner.id).await.received_events, 3);
    assert_eq!(
        fixture
            .server
            .session_events(&fixture.admin, &id.to_string(), 0)
            .await
            .unwrap()
            .len(),
        3
    );
}

#[tokio::test]
async fn mtls_renewal_rotates_fingerprint_and_new_certificate_reconnects() {
    let fixture = Fixture::new().await;
    let mut runner = fixture.enroll("runner").await;
    let mut original = runner.connect(0).await;
    let before = fixture.machine(&runner.id).await;
    let csr = gatehouse_identity::generate_csr().unwrap();
    let issued = runner
        .connector()
        .renew(&csr.certificate_request_pem)
        .await
        .unwrap();
    assert_ne!(
        fixture.machine(&runner.id).await.fingerprint,
        before.fingerprint
    );
    assert_eq!(
        runner
            .connector()
            .renew(&csr.certificate_request_pem)
            .await
            .unwrap()
            .certificate_pem,
        issued.certificate_pem
    );
    assert!(
        runner
            .connector()
            .renew(
                &gatehouse_identity::generate_csr()
                    .unwrap()
                    .certificate_request_pem
            )
            .await
            .is_err()
    );
    assert!(runner.connector().connect(runner.hello(0)).await.is_err());
    // Rotation preserves the established stream until its original certificate expires.
    let start = fixture.start();
    let id = start.request.session_id;
    fixture
        .server
        .start_session(&fixture.admin, &runner.id, start)
        .await
        .unwrap();
    assert!(matches!(
        receive(original.as_mut()).await.unwrap(),
        Some(ServerMessage::Start { .. })
    ));
    report_success(original.as_mut(), 1).await;
    original
        .send(ClientMessage::Event {
            sequence: 1,
            envelope: event(id, 1),
        })
        .await
        .unwrap();
    expect_ack(original.as_mut(), 1).await;
    runner.tls.client_certificate_pem = issued.certificate_pem;
    runner.tls.client_private_key_pem =
        orch_runtime::SecretString::new(csr.private_key_pem.expose_secret());
    let mut renewed = runner.connect(1).await;
    assert!(receive(original.as_mut()).await.is_err());
    fixture
        .server
        .revoke_machine(&fixture.admin, &runner.id)
        .await
        .unwrap();
    assert!(matches!(
        receive(renewed.as_mut()).await.unwrap(),
        Some(ServerMessage::Drain)
    ));
    assert!(
        runner
            .connector()
            .renew(&csr.certificate_request_pem)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn mtls_credential_redemption_binds_machine_and_rechecks_revocation() {
    use gatehouse_vault::{Access, CredentialMetadata, Delivery, LeaseRequest};
    use gatehouse_wire::{CredentialOwner, CredentialPurpose, HarnessKind};
    use orch_runtime::SecretString;
    let fixture = Fixture::new().await;
    let runner = fixture.enroll("runner").await;
    let other = fixture.enroll("other").await;
    let mut connection = runner.connect(0).await;
    let access = Access {
        actor_id: fixture.admin.actor_id,
        is_admin: true,
    };
    let metadata = CredentialMetadata {
        git: None,
        ai: None,
        id: "provider-key".into(),
        label: "Provider key".into(),
        owner: CredentialOwner::User(access.actor_id),
        is_active: true,
        allowed_profiles: vec![fixture.profile.id],
        allowed_harnesses: vec![HarnessKind::Claude],
        allowed_environment_names: vec!["API_KEY".into()],
        allowed_deliveries: vec![Delivery {
            purpose: CredentialPurpose::HarnessEnvironment,
            recipient: "provider.example".into(),
        }],
    };
    fixture
        .vault
        .put(
            access,
            metadata,
            SecretString::new("fake-provider-secret"),
            None,
        )
        .await
        .unwrap();
    let start = fixture.start();
    let id = start.request.session_id;
    let request = LeaseRequest {
        credential_id: "provider-key".into(),
        session_id: id,
        environment_name: "API_KEY".into(),
        purpose: CredentialPurpose::HarnessEnvironment,
        recipient: "provider.example".into(),
        ttl_seconds: 300,
    };
    fixture
        .server
        .start_with_credentials(&fixture.admin, &runner.id, start, vec![request])
        .await
        .unwrap();
    let Some(ServerMessage::Start { credentials, .. }) =
        receive(connection.as_mut()).await.unwrap()
    else {
        panic!("expected start assignment")
    };
    assert_eq!(credentials.len(), 1);
    let lease = &credentials[0];
    assert!(other.connector().redeem(lease).await.is_err());
    assert_eq!(
        runner
            .connector()
            .redeem(lease)
            .await
            .unwrap()
            .expose_secret(),
        "fake-provider-secret"
    );
    let mut forged = lease.clone();
    forged.recipient = "other.example".into();
    assert!(runner.connector().redeem(&forged).await.is_err());
    fixture.vault.revoke_lease(access, lease).await.unwrap();
    assert!(runner.connector().redeem(lease).await.is_err());
    fixture
        .server
        .revoke_machine(&fixture.admin, &runner.id)
        .await
        .unwrap();
    assert!(runner.connector().redeem(lease).await.is_err());
    let stored = fixture
        .server
        .store
        .get("assignments", &format!("{}-{:020}", runner.id, 1))
        .await
        .unwrap()
        .unwrap();
    assert!(!stored.value.to_string().contains("fake-provider-secret"));
}

#[cfg(target_os = "linux")]
#[path = "gateway/filesystem/tests.rs"]
mod filesystem;

#[cfg(target_os = "linux")]
#[path = "gateway/terminal/tests.rs"]
mod terminal;

#[path = "gateway/images.rs"]
mod images;

#[path = "gateway/editor.rs"]
mod editor;

#[path = "gateway/preview.rs"]
mod preview;

async fn catalog_runtime_report(
    fixture: &Fixture,
    machine_id: &str,
) -> gatehouse_wire::RuntimeReport {
    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };
    use tower::ServiceExt as _;

    let response = mochiba_router::router(fixture.server.clone())
        .oneshot(
            Request::builder()
                .uri("/api/v1/catalog/machines")
                .header("authorization", format!("Bearer {}", "b".repeat(64)))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let body: serde_json::Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 65_536).await.unwrap()).unwrap();
    let entry = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == machine_id)
        .unwrap();
    serde_json::from_value(entry["value"]["runtime_report"].clone()).unwrap()
}

#[tokio::test]
async fn runtime_inventory_tracks_authenticated_reports_without_profile_inference() {
    use gatehouse_wire::{
        EnforcementScope, ExecutionMechanism, HarnessIdentityMode, RuntimeBackend,
        RuntimePlacement, RuntimeReport,
    };

    let fixture = Fixture::new().await;
    let runner = fixture.enroll("runtime-reports").await;
    assert_eq!(fixture.machine(&runner.id).await.runtime_backend, None);
    assert_eq!(fixture.machine(&runner.id).await.runtime_report, None);
    let docker_report = RuntimeReport {
        placement: Some(RuntimePlacement::Host),
        mechanism: Some(ExecutionMechanism::DockerContainer),
        identity_mode: Some(HarnessIdentityMode::ContainerUser),
        enforcement_scope: Some(EnforcementScope::Container),
        limitations: vec![
            "Per-session network policy enforcement is not advertised by this container backend."
                .into(),
        ],
    };
    let mut hello = runner.hello(0);
    if let ClientMessage::Hello { heartbeat, .. } = &mut hello {
        heartbeat.runtime_backend = Some(RuntimeBackend::Docker);
        heartbeat.runtime_report = Some(docker_report.clone());
    }
    let mut connection = runner.connector().connect(hello).await.unwrap();
    assert_eq!(
        fixture.machine(&runner.id).await.runtime_backend,
        Some(RuntimeBackend::Docker)
    );
    assert_eq!(
        fixture.machine(&runner.id).await.runtime_report,
        Some(docker_report.clone())
    );
    assert_eq!(
        catalog_runtime_report(&fixture, &runner.id).await,
        docker_report
    );

    let ClientMessage::Hello { mut heartbeat, .. } = runner.hello(0) else {
        unreachable!()
    };
    let podman_report = RuntimeReport {
        placement: Some(RuntimePlacement::SharedContainer),
        mechanism: Some(ExecutionMechanism::PodmanContainer),
        identity_mode: Some(HarnessIdentityMode::ContainerUser),
        enforcement_scope: Some(EnforcementScope::Container),
        limitations: Vec::new(),
    };
    heartbeat.runtime_backend = Some(RuntimeBackend::Podman);
    heartbeat.runtime_report = Some(podman_report.clone());
    connection
        .send(ClientMessage::Heartbeat(heartbeat.clone()))
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while fixture.machine(&runner.id).await.runtime_backend != Some(RuntimeBackend::Podman) {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        fixture.machine(&runner.id).await.runtime_report,
        Some(podman_report)
    );
    let mut legacy = serde_json::to_value(heartbeat).unwrap();
    legacy.as_object_mut().unwrap().remove("runtime_backend");
    legacy.as_object_mut().unwrap().remove("runtime_report");
    connection
        .send(ClientMessage::Heartbeat(
            serde_json::from_value(legacy).unwrap(),
        ))
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while fixture.machine(&runner.id).await.runtime_backend.is_some()
            || fixture.machine(&runner.id).await.runtime_report.is_some()
        {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}
