use super::*;
use gatehouse_wire::{ActorId, FilesystemRequest, RequestId, SessionId};
use mochiba_checkpoint::PackedWorkspace;

#[test]
fn checkpoint_receipt_survives_revocation_before_replay() {
    let workspace = PackedWorkspace::pack(&std::collections::BTreeMap::new()).unwrap();
    let manifest = workspace.manifest();
    let request = FilesystemRequest {
        request_id: RequestId::new(),
        actor_id: ActorId::new(),
        session_id: SessionId::new(),
        root_id: "workspace".into(),
        path: String::new(),
        operation: FilesystemOperation::RestoreWorkspace { workspace },
    };
    let denied = request.with_operation(FilesystemOperation::RestoreWorkspaceArchive { manifest });
    let assignment = |request| ServerMessage::Filesystem {
        traceparent: None,
        sequence: 17,
        expires_at_unix_seconds: 42,
        request,
    };
    assert_eq!(
        assignment_fingerprint(&assignment(request)).unwrap(),
        assignment_fingerprint(&assignment(denied)).unwrap()
    );
}
