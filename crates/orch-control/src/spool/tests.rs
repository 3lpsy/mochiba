use std::collections::VecDeque;
use std::sync::Arc;

use gatehouse_wire::{EventEnvelope, HarnessEvent, ProfileId, SessionId, SessionStatus};

use super::{Spool, SpoolIdentity};
use crate::reconcile::ReplayState;
use crate::{ClientMessage, ControlError};

fn identity() -> SpoolIdentity {
    SpoolIdentity {
        orchestrator_id: "orch-1".into(),
        profile_id: ProfileId::new(),
        endpoint: "https://gatehouse.example.test".into(),
    }
}

fn event(sequence: u64) -> ClientMessage {
    ClientMessage::Event {
        sequence,
        envelope: EventEnvelope {
            session_id: SessionId::new(),
            sequence,
            emitted_at_unix_ms: 1,
            event: HarnessEvent::Status {
                status: SessionStatus::Running,
            },
        },
    }
}

#[test]
fn reopen_preserves_replay_receipts_and_acknowledgments() {
    let temporary = tempfile::TempDir::new().unwrap();
    let path = temporary.path().join("control");
    let identity = identity();
    let spool = Arc::new(Spool::open(&path, identity.clone(), 2, 4096).unwrap());
    let mut state = ReplayState {
        spool: Some(spool.clone()),
        ..ReplayState::default()
    };
    state.assignments = 1;
    state.receipts.insert(1, ([7; 32], false));
    state
        .failures
        .insert(1, crate::AssignmentFailure::HarnessTimeout);
    state.push(event(1), 2, 4096).unwrap();
    assert!(Spool::open(&path, identity.clone(), 2, 4096).is_err());
    drop(state);
    drop(spool);
    let spool = Arc::new(Spool::open(&path, identity.clone(), 2, 4096).unwrap());
    let mut restored = spool.load().unwrap();
    assert_eq!(restored.assignments, 1);
    assert_eq!(restored.receipts.get(&1), Some(&([7; 32], false)));
    assert_eq!(
        restored.failures.get(&1),
        Some(&crate::AssignmentFailure::HarnessTimeout)
    );
    assert_eq!(restored.pending.len(), 1);
    restored.spool = Some(spool.clone());
    restored.acknowledge(1).unwrap();
    drop(restored);
    drop(spool);
    let reopened = Spool::open(&path, identity, 2, 4096).unwrap();
    let acknowledged = reopened.load().unwrap();
    assert_eq!(acknowledged.acknowledged_events, 1);
    assert!(acknowledged.pending.is_empty());
}

#[test]
fn namespace_and_corrupted_snapshots_fail_closed() {
    let temporary = tempfile::TempDir::new().unwrap();
    let path = temporary.path().join("control");
    let mut identity = identity();
    let spool = Spool::open(&path, identity.clone(), 2, 4096).unwrap();
    spool.save(&ReplayState::default()).unwrap();
    drop(spool);
    identity.profile_id = ProfileId::new();
    let other = Spool::open(&path, identity.clone(), 2, 4096).unwrap();
    assert!(matches!(other.load(), Err(ControlError::Unauthorized)));
    drop(other);
    std::fs::write(path.join("replay.json"), b"truncated").unwrap();
    assert!(
        Spool::open(&path, identity, 2, 4096)
            .unwrap()
            .load()
            .is_err()
    );
}

#[test]
fn snapshots_validate_counters_bounds_and_sequences() {
    let mut state = ReplayState::default();
    state.push(event(1), 1, 4096).unwrap();
    assert!(state.push(event(2), 1, 4096).is_err());
    assert!(state.ensure_valid(0, 4096).is_err());
    state.pending = VecDeque::new();
    assert!(state.ensure_valid(1, 4096).is_err());
}

#[test]
fn restart_does_not_reexecute_an_unfinished_assignment() {
    let temporary = tempfile::TempDir::new().unwrap();
    let path = temporary.path().join("control");
    let identity = identity();
    let spool = Spool::open(&path, identity.clone(), 2, 4096).unwrap();
    let state = ReplayState {
        intent: Some((1, [9; 32])),
        ..ReplayState::default()
    };
    spool.save(&state).unwrap();
    drop(spool);
    let spool = Arc::new(Spool::open(&path, identity, 2, 4096).unwrap());
    let mut restored = spool.load().unwrap();
    restored.spool = Some(spool.clone());
    restored.recover_intent().unwrap();
    assert_eq!(restored.assignments, 1);
    assert_eq!(restored.receipts.get(&1), Some(&([9; 32], false)));
    assert!(spool.load().unwrap().intent.is_none());
}

#[cfg(unix)]
#[test]
fn spool_rejects_shared_and_symlinked_directories() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let temporary = tempfile::TempDir::new().unwrap();
    let path = temporary.path().join("shared");
    std::fs::create_dir(&path).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(Spool::open(&path, identity(), 2, 4096).is_err());
    let link = temporary.path().join("link");
    symlink(&path, &link).unwrap();
    assert!(Spool::open(&link, identity(), 2, 4096).is_err());
}
