use super::{Driver, confirm_cleanup, request, test_registry};
use axum::http::StatusCode;
use gatehouse_conversation::{ForkCheckpoint, RestoreScope, RevertThread};
use gatehouse_wire::*;
use gatehouse_workspace::{
    Durability, PlacementPolicy, TransferPolicy, Workspace, WorkspaceAccess, WorkspaceSource,
};
use mochiba_accounts::{ApiTokens, UserAccounts};
use mochiba_accounts::{CreateUser, IssueToken};
use mochiba_checkpoint::{CheckpointFile, PackedWorkspace};
use mochiba_conversations::ConversationCheckpointsFork;
use mochiba_enrollment::EnrollmentService;
use mochiba_filesystem::FilesystemResult;
use mochiba_gateway::{MachineStream, testing::AssignmentFrames};
use mochiba_session_commands::SessionCommands;
use mochiba_session_events::SessionIngest;
use mochiba_sessions::SessionAdmission;
use mochiba_state::{Gatehouse, Machine, Principal};
use mochiba_workers::{WorkerAdmission, WorkerLeases, WorkerReconcile};
use orch_control::{FilesystemOutcome, ServerMessage};
use serde_json::json;
use std::{collections::BTreeSet, time::Duration};
use wire_workers::{LeaseRequest, WorkerLeaseState};

struct Worker {
    id: String,
    connection: RequestId,
}

impl Worker {
    async fn reserve(
        server: &Gatehouse,
        owner: &Principal,
        driver: &Driver,
        session: SessionId,
    ) -> Self {
        let lease = server
            .request_worker(
                owner,
                session.as_uuid(),
                &LeaseRequest {
                    template_id: "small".into(),
                    session_id: Some(session),
                },
            )
            .await
            .unwrap();
        let (compute, token) = loop {
            if let Some(seed) = driver.bootstrap.lock().await.take() {
                break seed;
            }
            tokio::task::yield_now().await;
        };
        server
            .enroll(&orch_control::EnrollmentRpcRequest {
                machine_name: deployer::Bootstrap::machine_name(compute),
                certificate_request_pem: gatehouse_identity::generate_csr()
                    .unwrap()
                    .certificate_request_pem
                    .into_bytes(),
                bootstrap_token: token,
            })
            .await
            .unwrap();
        let (_, machine): (_, Machine) = server
            .document("machines", &lease.machine_id)
            .await
            .unwrap();
        assert!(
            server
                .ensure_worker_assignment(&machine, owner, SessionId::new())
                .await
                .is_err()
        );
        let connection = RequestId::new();
        server
            .accept_hello(
                &machine.id,
                &machine.fingerprint,
                connection,
                orch_control::Heartbeat {
                    orchestrator_id: machine.id.clone(),
                    version: "test".into(),
                    capacity: 1,
                    capabilities: BTreeSet::new(),
                    acp_agents: Vec::new(),
                    runtime_backend: None,
                    runtime_report: None,
                    workspace_git_origins: vec![],
                    is_workspace_git_credentials_available: false,
                    is_workspace_git_ssh_known_hosts_available: false,
                    supports_staged_git_workspaces: false,
                    shared_storage_roots: std::collections::BTreeMap::new(),
                },
                0,
                RequestId::new(),
            )
            .await
            .unwrap();
        let slot = server
            .store
            .list("worker_slots", 1)
            .await
            .unwrap()
            .pop()
            .unwrap();
        loop {
            server
                .reconcile_worker(session.as_uuid(), &slot.id, slot.revision)
                .await
                .unwrap();
            let (_, record): (_, mochiba_state::workers::Record) = server
                .document("worker_leases", &session.to_string())
                .await
                .unwrap();
            if record.lease.state == WorkerLeaseState::Ready {
                break;
            }
            tokio::task::yield_now().await;
        }
        Self {
            id: machine.id,
            connection,
        }
    }

    async fn assignment(&self, server: &Gatehouse, sequence: u64) -> ServerMessage {
        let id = format!("{}-{sequence:020}", self.id);
        loop {
            if let Some(row) = server.store.get("assignments", &id).await.unwrap() {
                return serde_json::from_value(row.value).unwrap();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn start(&self, server: &Gatehouse, owner: &Principal, session: SessionId) {
        let ServerMessage::Start {
            envelope,
            workspace: Some(binding),
            ..
        } = self.assignment(server, 1).await
        else {
            panic!("expected managed workspace start");
        };
        assert_eq!(envelope.request.session_id, session);
        assert_eq!(binding.actor_id, owner.actor_id);
        assert_eq!(binding.session_id, session);
        assert!(binding.is_managed);
        assert!(
            binding
                .checkpoint_rules
                .unwrap()
                .excludes
                .contains(&"scratch.tmp".to_owned())
        );
        server
            .assignment_result(&self.id, self.connection, 1, true, None)
            .await
            .unwrap();
        server
            .ingest(
                &self.id,
                self.connection,
                1,
                EventEnvelope {
                    session_id: session,
                    sequence: 1,
                    emitted_at_unix_ms: 1,
                    event: HarnessEvent::Status {
                        status: SessionStatus::Ready,
                    },
                },
            )
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn revert_restores_history_and_files_after_a_session_worker_is_destroyed() {
    tokio::time::timeout(Duration::from_secs(12), restore())
        .await
        .unwrap();
}

async fn restore() {
    let (_dir, mut server, admin, start, _) = crate::conversation::workflow_fixture().await;
    let profile = start.request.profile_id;
    let driver = test_registry(&mut server, profile);
    let (owner, token) = owner_account(&server, &admin, profile).await;
    let source = SessionId::new();
    let old = Worker::reserve(&server, &owner, &driver, source).await;
    launch_scratch(&server, &owner, &token, start, source, &old).await;
    checkpoint_turn(&server, &owner, source, &old).await;
    release_source(&server, &owner, source, &old).await;
    let destination = SessionId::new();
    let new = Worker::reserve(&server, &owner, &driver, destination).await;
    assert_ne!(new.id, old.id);
    replace_worker(&server, &owner, &token, source, destination, &new).await;
}

async fn owner_account(
    server: &Gatehouse,
    admin: &Principal,
    profile: ProfileId,
) -> (Principal, String) {
    let owner = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        profiles: [profile].into(),
        targets: ["local".into()].into(),
    };
    server
        .create_user(
            admin,
            CreateUser {
                principal: owner.clone(),
                username: "writer".into(),
                password: None,
            },
        )
        .await
        .unwrap();
    let token = server
        .issue_token(
            admin,
            IssueToken {
                principal: owner.clone(),
                expires_at: mochiba_state::now() + 60,
            },
        )
        .await
        .unwrap();
    (owner, token)
}

async fn launch_scratch(
    server: &Gatehouse,
    owner: &Principal,
    token: &str,
    mut start: StartSessionEnvelope,
    source: SessionId,
    old: &Worker,
) {
    let profile = start.request.profile_id;
    let mut work = Workspace {
        id: "travel".into(),
        label: "Scratch".into(),
        owner_id: owner.actor_id,
        enabled: true,
        allowed_profiles: [profile].into(),
        access: WorkspaceAccess::default(),
        source: WorkspaceSource::Empty,
        durability: Durability::Scratch,
        placement: PlacementPolicy::Orchestrator {
            machine_id: old.id.clone(),
        },
        transfer: TransferPolicy::default(),
    };
    work.transfer.excludes.push("scratch.tmp".into());
    let (status, body) = request(
        server,
        "PUT",
        "/api/v1/workspaces/travel",
        token,
        json!({"expected_revision":null,"value":work}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    start.actor_id = owner.actor_id;
    start.idempotency_key = CommandId::new();
    start.request.owner_id = owner.actor_id;
    start.request.session_id = source;
    start.request.options.model = None;
    let (status, body) = request(
        server,
        "POST",
        "/api/v1/workspaces/travel/sessions",
        token,
        json!({"expected_revision":1,"envelope":start}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    old.start(server, owner, source).await;
}

async fn checkpoint_turn(server: &Gatehouse, owner: &Principal, source: SessionId, old: &Worker) {
    let turn = TurnId::new();
    server
        .command(
            owner,
            CommandEnvelope {
                actor_id: owner.actor_id,
                session_id: source,
                command_id: CommandId::new(),
                command: HarnessCommand::SendMessage {
                    turn_id: turn,
                    text: "Remember the specimen".into(),
                },
            },
        )
        .await
        .unwrap();
    server
        .assignment_result(&old.id, old.connection, 2, true, None)
        .await
        .unwrap();
    let files = [(
        "notes.txt".into(),
        CheckpointFile::new(b"specimen bytes", false).unwrap(),
    )]
    .into();
    server
        .ingest_checkpoint(
            &old.id,
            old.connection,
            2,
            EventEnvelope {
                session_id: source,
                sequence: 2,
                emitted_at_unix_ms: 2,
                event: HarnessEvent::TurnCompleted {
                    turn_id: turn,
                    is_success: true,
                    summary: None,
                },
            },
            Some(PackedWorkspace::pack(&files).unwrap()),
        )
        .await
        .unwrap();
}

async fn release_source(server: &Gatehouse, owner: &Principal, source: SessionId, old: &Worker) {
    server
        .release_worker(owner, source.as_uuid())
        .await
        .unwrap();
    confirm_cleanup(server, source.as_uuid()).await;
    let (_, machine): (_, Machine) = server.document("machines", &old.id).await.unwrap();
    assert!(machine.is_revoked);
    assert_eq!(
        server
            .session(owner, &source.to_string())
            .await
            .unwrap()
            .value
            .status,
        "reconciliation_required"
    );
}

async fn replace_worker(
    server: &Gatehouse,
    owner: &Principal,
    token: &str,
    source: SessionId,
    destination: SessionId,
    new: &Worker,
) {
    let replacement = ForkCheckpoint {
        destination,
        launch_id: CommandId::new(),
        machine_id: new.id.clone(),
        is_review: false,
        scope: RestoreScope::ConversationAndFiles,
        target: None,
        workspace_path: None,
        workspace_id: None,
    };
    let restricted = Principal {
        targets: BTreeSet::new(),
        ..owner.clone()
    };
    assert!(matches!(
        server
            .fork_checkpoint(&restricted, source, 2, &replacement)
            .await,
        Err(mochiba_state::ServerError::Forbidden)
    ));
    let revert = RevertThread {
        expected_active: source,
        expected_sequence: 2,
        replacement,
    };
    let url = format!("/api/v1/sessions/{source}/checkpoints/2/revert");
    tokio::join!(
        async {
            let (status, reply) = request(server, "POST", &url, token, json!(revert)).await;
            assert_eq!(status, StatusCode::OK, "{reply}");
            assert_eq!(reply["id"], source.to_string());
            assert_eq!(reply["active_session_id"], destination.to_string());
        },
        async {
            new.start(server, owner, destination).await;
            let assignment = new.assignment(server, 2).await;
            assert!(
                matches!(&assignment, ServerMessage::Filesystem { request, .. }
                if matches!(&request.operation, FilesystemOperation::RestoreWorkspaceArchive { .. }))
            );
            let frames = server
                .assignment_frames(&new.id, new.connection, assignment)
                .await;
            let [frame] = frames.as_slice() else {
                panic!("expected inline transfer for a small workspace");
            };
            let ServerMessage::Filesystem { request, .. } = frame.decode().unwrap() else {
                panic!("expected workspace restore");
            };
            assert_eq!(request.session_id, destination);
            let FilesystemOperation::RestoreWorkspace { workspace } = request.operation else {
                panic!("expected checkpoint bytes");
            };
            assert_eq!(
                workspace.unpack().unwrap()["notes.txt"].bytes().unwrap(),
                b"specimen bytes"
            );
            server
                .accept_filesystem_result(
                    &new.id,
                    new.connection,
                    2,
                    request.request_id,
                    FilesystemOutcome::Success {
                        response: FilesystemResponse::RestoredWorkspace,
                    },
                )
                .await
                .unwrap();
        }
    );
    let (status, body) = request(
        server,
        "GET",
        &format!("/api/v1/sessions/{destination}/restored-history"),
        token,
        serde_json::Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let history: gatehouse_conversation::RestoredHistory = serde_json::from_value(body).unwrap();
    assert!(
        history.items.iter().any(|entry| entry.role == "user"
            && entry.text.lines().next() == Some("Remember the specimen"))
    );
}
