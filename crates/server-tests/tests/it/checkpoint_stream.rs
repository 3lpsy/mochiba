use crate::workspaces::{definition, launch};
use gatehouse_conversation::{RestoreCheckpoint, RestoreScope};
use gatehouse_wire::{
    EventEnvelope, FilesystemOperation, FilesystemResponse, HarnessEvent, RequestId, SessionAction,
    SessionId, SessionStatus, TurnId,
};
use mochiba_checkpoint::{CaptureRules, PackedWorkspace};
use mochiba_conversations::{
    ConversationCheckpointsArchive as _, ConversationCheckpointsRestore as _,
};
use mochiba_filesystem::FilesystemResult as _;
use mochiba_gateway::{
    MachineStream as _,
    testing::{CheckpointStream as _, StreamIdentity},
};
use mochiba_session_events::SessionIngest as _;
use mochiba_sessions::{SessionPolicy as _, SessionWorkspace as _};
use mochiba_state::{Gatehouse, Machine, Principal, Profile};
use mochiba_workspaces::WorkspaceService as _;
use orch_control::{CheckpointFrames, ClientMessage, ServerMessage, checkpoint_frames};
use std::{fs, os::unix::fs::PermissionsExt, path::Path, time::Duration};
use tokio::sync::mpsc;

fn filesystem(path: &Path, stage: &Path) -> orch_filesystem::LocalFilesystem {
    orch_filesystem::LocalFilesystem::new_with_staging(
        path,
        SessionId::new(),
        "workspace".into(),
        true,
        stage,
    )
    .unwrap()
}

fn identity(machine: &Machine) -> StreamIdentity {
    StreamIdentity {
        id: machine.id.clone(),
        connection: machine.connection_id.unwrap(),
        certificate_expiry: machine.expires_at,
    }
}

async fn completed_upload(
    server: &Gatehouse,
    machine: &Machine,
    source: SessionId,
    archive: PackedWorkspace,
) {
    let header = ClientMessage::Event {
        sequence: 1,
        envelope: EventEnvelope {
            session_id: source,
            sequence: 1,
            emitted_at_unix_ms: 123,
            event: HarnessEvent::TurnCompleted {
                turn_id: TurnId::new(),
                is_success: true,
                summary: Some("Saved fixtures".into()),
            },
        },
    };
    let mut upload = None;
    let identity = identity(machine);
    let manifest = archive.manifest();
    let mut frames = checkpoint_frames(&header, &manifest, &archive).unwrap();
    assert!(
        server
            .receive_checkpoint_frame(&identity, &frames.next().unwrap(), &mut upload)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        server
            .receive_checkpoint_frame(&identity, &frames.next().unwrap(), &mut upload)
            .await
            .unwrap()
            .is_none()
    );
    // Losing a connection before the final frame must leave both the event and its checkpoint unpublished.
    drop(upload);
    assert!(
        server
            .store
            .get("checkpoint_files", &format!("{source}-{:020}", 1))
            .await
            .unwrap()
            .is_none()
    );
    let mut upload = None;
    let mut received = None;
    for frame in checkpoint_frames(&header, &manifest, &archive).unwrap() {
        received = server
            .receive_checkpoint_frame(&identity, &frame, &mut upload)
            .await
            .unwrap();
    }
    let ClientMessage::TurnCheckpoint {
        sequence,
        envelope,
        workspace,
    } = received.unwrap().message
    else {
        panic!("missing completed upload")
    };
    assert_eq!(
        server
            .ingest_checkpoint(
                &machine.id,
                identity.connection,
                sequence,
                envelope,
                Some(workspace)
            )
            .await
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn replacement_worker_restores_a_chunked_workspace_after_source_removal() {
    let (_dir, server, actor, mut profile) = launch::fixture().await;
    profile
        .allowed_actions
        .extend([SessionAction::CreateFiles, SessionAction::BrowseFiles]);
    server
        .put_profile(&actor, Some(1), profile.clone())
        .await
        .unwrap();
    let source_launch = launch::request(&actor, &profile);
    let source = source_launch.envelope.request.session_id;
    server
        .start_workspace(&actor, "workspace-test", source_launch)
        .await
        .unwrap();
    let (machine_row, machine): (_, Machine) = server
        .document("machines", "workspace-machine")
        .await
        .unwrap();
    let source_dir = tempfile::tempdir().unwrap();
    let stage = tempfile::tempdir().unwrap();
    fs::set_permissions(stage.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let mut bytes = vec![0u8; 2 * 1024 * 1024];
    getrandom::fill(&mut bytes).unwrap();
    fs::write(source_dir.path().join("fixture.bin"), &bytes).unwrap();
    fs::write(source_dir.path().join("main.rs"), "fn main() {}\n").unwrap();
    fs::write(source_dir.path().join(".env"), "private").unwrap();
    let rules = CaptureRules {
        max_file_bytes: 4 << 20,
        max_snapshot_bytes: 4 << 20,
        honor_gitignore: true,
        excludes: vec![],
    };
    let saved = filesystem(source_dir.path(), stage.path())
        .capture_checkpoint(&rules)
        .unwrap();
    let manifest = saved.manifest();
    assert!(manifest.encoded_bytes > orch_control::MAX_FRAME_BYTES);
    completed_upload(&server, &machine, source, saved).await;
    source_dir.close().unwrap();
    server
        .store
        .apply(vec![gatehouse_store::Change {
            kind: "machines".into(),
            id: machine.id.clone(),
            expected_revision: Some(machine_row.revision + 1),
            value: None,
        }])
        .await
        .unwrap();

    let (replacement, destination) = replacement_worker(&server, &actor, &profile, machine).await;
    let identity = identity(&replacement);
    let restoring = server.restore_checkpoint(
        &actor,
        source,
        1,
        RestoreCheckpoint {
            destination,
            scope: RestoreScope::ConversationAndFiles,
        },
    );
    let deliver = deliver_files(&server, &identity, stage.path(), &rules, &bytes, &manifest);
    let (checkpoint, ()) = tokio::join!(restoring, deliver);
    assert!(checkpoint.unwrap().has_workspace_changeset);
    let part = format!("{}-0", manifest.sha256);
    let (doc, mut chunk): (_, String) = server
        .document("checkpoint_blob_parts", &part)
        .await
        .unwrap();
    let changed = if chunk.starts_with('a') { "b" } else { "a" };
    chunk.replace_range(..1, changed);
    server
        .save("checkpoint_blob_parts", &part, Some(doc.revision), &chunk)
        .await
        .unwrap();
    assert!(server.checkpoint_archive(&manifest.sha256).await.is_err());
}

async fn replacement_worker(
    server: &Gatehouse,
    actor: &Principal,
    profile: &Profile,
    machine: Machine,
) -> (Machine, SessionId) {
    let mut replacement = machine;
    replacement.id = "replacement".into();
    replacement.runtime_epoch = Some(RequestId::new());
    replacement.connection_id = Some(RequestId::new());
    replacement.next_assignment = 0;
    server
        .save("machines", &replacement.id, None, &replacement)
        .await
        .unwrap();
    let mut destination_workspace = definition(actor.actor_id, profile.id);
    destination_workspace.id = "replacement-workspace".into();
    server
        .put_workspace(actor, None, destination_workspace)
        .await
        .unwrap();
    let destination_launch = launch::request(actor, profile);
    let destination = destination_launch.envelope.request.session_id;
    server
        .start_workspace(actor, "replacement-workspace", destination_launch)
        .await
        .unwrap();
    let identity = identity(&replacement);
    server
        .assignment_result(&replacement.id, identity.connection, 1, true, None)
        .await
        .unwrap();
    server
        .ingest(
            &replacement.id,
            identity.connection,
            1,
            EventEnvelope {
                session_id: destination,
                sequence: 1,
                emitted_at_unix_ms: 321,
                event: HarnessEvent::Status {
                    status: SessionStatus::Ready,
                },
            },
        )
        .await
        .unwrap();
    (replacement, destination)
}

async fn deliver_files(
    server: &Gatehouse,
    identity: &StreamIdentity,
    stage: &Path,
    rules: &CaptureRules,
    bytes: &[u8],
    manifest: &mochiba_checkpoint::ArchiveManifest,
) {
    let assignment: ServerMessage = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(row) = server
                .store
                .get("assignments", "replacement-00000000000000000002")
                .await
                .unwrap()
            {
                break serde_json::from_value(row.value).unwrap();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    revoked_restore_has_no_file_data(server, identity, &assignment).await;
    let (send, mut recv) = mpsc::channel(32);
    server
        .send_checkpoint_assignment(&send, identity, assignment)
        .await
        .unwrap();
    drop(send);
    let (mut frames, observed) =
        CheckpointFrames::<ServerMessage>::start(&recv.recv().await.unwrap().unwrap()).unwrap();
    assert_eq!(&observed, manifest);
    while let Some(frame) = recv.recv().await {
        frames.push(&frame.unwrap()).unwrap();
    }
    let (header, archive) = frames.finish().unwrap();
    let ServerMessage::Filesystem {
        sequence, request, ..
    } = header
    else {
        panic!("missing restore")
    };
    let target = tempfile::tempdir().unwrap();
    filesystem(target.path(), stage)
        .restore_checkpoint(&archive, rules)
        .unwrap();
    assert_eq!(fs::read(target.path().join("fixture.bin")).unwrap(), bytes);
    assert_eq!(
        fs::read_to_string(target.path().join("main.rs")).unwrap(),
        "fn main() {}\n"
    );
    assert!(!target.path().join(".env").exists());
    server
        .accept_filesystem_result(
            &identity.id,
            identity.connection,
            sequence,
            request.request_id,
            orch_control::FilesystemOutcome::Success {
                response: FilesystemResponse::RestoredWorkspace,
            },
        )
        .await
        .unwrap();
}

async fn revoked_restore_has_no_file_data(
    server: &Gatehouse,
    identity: &StreamIdentity,
    assignment: &ServerMessage,
) {
    let ServerMessage::Filesystem { request, .. } = assignment else {
        panic!("expected restore assignment")
    };
    let key = request.actor_id.to_string();
    let (row, mut user): (_, mochiba_accounts::User) =
        server.document("users", &key).await.unwrap();
    user.enabled = false;
    server
        .save("users", &key, Some(row.revision), &user)
        .await
        .unwrap();
    let (send, mut recv) = mpsc::channel(32);
    server
        .send_checkpoint_assignment(&send, identity, assignment.clone())
        .await
        .unwrap();
    drop(send);
    let frame = recv.recv().await.unwrap().unwrap();
    let denied: ServerMessage = frame.decode().unwrap();
    assert!(
        matches!(denied, ServerMessage::Filesystem { request, .. } if matches!(request.operation, FilesystemOperation::RestoreWorkspaceArchive { .. }))
    );
    assert!(recv.recv().await.is_none());
    user.enabled = true;
    server
        .save("users", &key, Some(row.revision + 1), &user)
        .await
        .unwrap();
}
