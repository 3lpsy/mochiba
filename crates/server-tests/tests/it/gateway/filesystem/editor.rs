use super::{Fixture, completed, submit_http};
use gatehouse_wire::{
    FilesystemOperation, FilesystemRequest, FilesystemResponse, RequestId, SessionAction,
};
use mochiba_filesystem::FilesystemRequests as _;
use mochiba_sessions::SessionPolicy as _;
use orch_control::{FilesystemFailure, FilesystemOutcome};

pub(super) async fn exercise(fixture: &Fixture, read: &FilesystemRequest) {
    let FilesystemOutcome::Success {
        response: FilesystemResponse::Read { version, .. },
    } = completed(fixture, read).await
    else {
        panic!("read response required")
    };
    let write = FilesystemRequest {
        request_id: RequestId::new(),
        operation: FilesystemOperation::Write {
            bytes: b"saved edit".to_vec(),
            expected_version: version,
        },
        ..read.clone()
    };
    submit_http(fixture, &write).await;
    assert!(matches!(
        completed(fixture, &write).await,
        FilesystemOutcome::Success {
            response: FilesystemResponse::Written { .. }
        }
    ));
    let stale = FilesystemRequest {
        request_id: RequestId::new(),
        ..write.clone()
    };
    submit_http(fixture, &stale).await;
    assert_eq!(
        completed(fixture, &stale).await,
        FilesystemOutcome::Failed {
            reason: FilesystemFailure::Conflict
        }
    );
    let mut profile = fixture.profile.clone();
    profile.allowed_actions.remove(&SessionAction::WriteFiles);
    fixture
        .server
        .put_profile(&fixture.admin, Some(2), profile)
        .await
        .unwrap();
    let denied = FilesystemRequest {
        request_id: RequestId::new(),
        ..write
    };
    assert!(matches!(
        fixture
            .server
            .request_filesystem(&fixture.admin, denied)
            .await,
        Err(mochiba_state::ServerError::Forbidden)
    ));
}
