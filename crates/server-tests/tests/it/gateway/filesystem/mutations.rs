use super::{Fixture, completed, launch, submit_http};
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use gatehouse_wire::{
    CommandEnvelope, CommandId, FilesystemOperation, FilesystemRequest, FilesystemResponse,
    HarnessCommand, RequestId, SessionAction,
};
use mochiba_session_commands::SessionCommands as _;
use mochiba_sessions::{SessionAdmission as _, SessionPolicy as _};
use orch_control::{FilesystemFailure, FilesystemOutcome};
use tower::ServiceExt;

async fn post_status(fixture: &Fixture, request: &FilesystemRequest) -> StatusCode {
    mochiba_router::router(fixture.server.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/v1/sessions/{}/filesystem",
                    request.session_id
                ))
                .header("authorization", format!("Bearer {}", "b".repeat(64)))
                .header("content-type", "application/json")
                .body(Body::from(serde_json::to_vec(request).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap()
        .status()
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn filesystem_mutations_enforce_distinct_grants_and_conflicts() {
    let root = tempfile::tempdir_in("/dev/shm").unwrap();
    let workspace = root.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    let mut fixture = Fixture::new().await;
    fixture.profile.workspace_roots = vec![workspace.to_string_lossy().into_owned()];
    fixture.profile.allowed_actions.extend([
        SessionAction::BrowseFiles,
        SessionAction::CreateFiles,
        SessionAction::WriteFiles,
        SessionAction::DeleteFiles,
    ]);
    fixture
        .server
        .put_profile(&fixture.admin, Some(1), fixture.profile.clone())
        .await
        .unwrap();
    let runner = fixture.enroll("files-mutations").await;
    let (mut control, manager) =
        launch(&fixture, &runner.id, runner.connector(), root.path()).await;
    let mut start = fixture.start();
    start.request.workspace = workspace.to_string_lossy().into_owned();
    let session_id = start.request.session_id;
    fixture
        .server
        .start_session(&fixture.admin, &runner.id, start)
        .await
        .unwrap();

    let mk = |path: &str, operation: FilesystemOperation| FilesystemRequest {
        request_id: RequestId::new(),
        actor_id: fixture.admin.actor_id,
        session_id,
        root_id: "workspace".into(),
        path: path.into(),
        operation,
    };

    // Capabilities advertise mkdir, rename, and delete on a full-grant session.
    let caps = mk("", FilesystemOperation::Capabilities);
    submit_http(&fixture, &caps).await;
    assert!(matches!(
        completed(&fixture, &caps).await,
        FilesystemOutcome::Success {
            response: FilesystemResponse::Capabilities {
                is_read_supported: true,
                is_create_supported: true,
                is_write_supported: true,
                is_mkdir_supported: true,
                is_rename_supported: true,
                is_delete_supported: true,
                is_session_stopped: false,
                ..
            }
        }
    ));

    // Mkdir + Create + Rename + Conflict + Delete end-to-end.
    let mkdir_req = mk("docs", FilesystemOperation::Mkdir);
    submit_http(&fixture, &mkdir_req).await;
    let FilesystemOutcome::Success {
        response: FilesystemResponse::DirectoryCreated { entry: dir_entry },
    } = completed(&fixture, &mkdir_req).await
    else {
        panic!("mkdir succeeded");
    };
    assert!(dir_entry.is_directory);

    let create_req = mk(
        "docs/a.txt",
        FilesystemOperation::Create {
            bytes: b"alpha".to_vec(),
        },
    );
    submit_http(&fixture, &create_req).await;
    let FilesystemOutcome::Success {
        response: FilesystemResponse::Created { entry: file_entry },
    } = completed(&fixture, &create_req).await
    else {
        panic!("create succeeded");
    };

    // Stale expected_version returns Conflict on rename.
    let stale_rename = mk(
        "docs/a.txt",
        FilesystemOperation::Rename {
            destination: "docs/b.txt".into(),
            expected_version: "stale".into(),
        },
    );
    submit_http(&fixture, &stale_rename).await;
    assert_eq!(
        completed(&fixture, &stale_rename).await,
        FilesystemOutcome::Failed {
            reason: FilesystemFailure::Conflict
        }
    );

    let rename_req = mk(
        "docs/a.txt",
        FilesystemOperation::Rename {
            destination: "docs/b.txt".into(),
            expected_version: file_entry.version,
        },
    );
    submit_http(&fixture, &rename_req).await;
    let FilesystemOutcome::Success {
        response: FilesystemResponse::Renamed { entry: moved },
    } = completed(&fixture, &rename_req).await
    else {
        panic!("rename succeeded");
    };

    // Non-empty dir delete returns Conflict.
    let stat_dir = mk("docs", FilesystemOperation::Stat);
    submit_http(&fixture, &stat_dir).await;
    let FilesystemOutcome::Success {
        response: FilesystemResponse::Stat { entry: dir_stat },
    } = completed(&fixture, &stat_dir).await
    else {
        panic!("stat dir");
    };
    let non_empty_del = mk(
        "docs",
        FilesystemOperation::Delete {
            expected_version: dir_stat.version,
        },
    );
    submit_http(&fixture, &non_empty_del).await;
    assert_eq!(
        completed(&fixture, &non_empty_del).await,
        FilesystemOutcome::Failed {
            reason: FilesystemFailure::Conflict
        }
    );

    // Revoking DeleteFiles denies delete while keeping rename/mkdir allowed.
    let mut no_delete = fixture.profile.clone();
    no_delete
        .allowed_actions
        .remove(&SessionAction::DeleteFiles);
    fixture
        .server
        .put_profile(&fixture.admin, Some(2), no_delete.clone())
        .await
        .unwrap();
    assert_eq!(
        post_status(
            &fixture,
            &mk(
                "docs/b.txt",
                FilesystemOperation::Delete {
                    expected_version: moved.version.clone(),
                },
            ),
        )
        .await,
        StatusCode::FORBIDDEN
    );

    // Revoking WriteFiles denies rename while CreateFiles still allows mkdir.
    let mut create_only = no_delete;
    create_only
        .allowed_actions
        .remove(&SessionAction::WriteFiles);
    fixture
        .server
        .put_profile(&fixture.admin, Some(3), create_only.clone())
        .await
        .unwrap();
    assert_eq!(
        post_status(
            &fixture,
            &mk(
                "docs/b.txt",
                FilesystemOperation::Rename {
                    destination: "docs/c.txt".into(),
                    expected_version: moved.version.clone(),
                },
            ),
        )
        .await,
        StatusCode::FORBIDDEN
    );
    let mkdir_allowed = mk("extra", FilesystemOperation::Mkdir);
    submit_http(&fixture, &mkdir_allowed).await;
    assert!(matches!(
        completed(&fixture, &mkdir_allowed).await,
        FilesystemOutcome::Success {
            response: FilesystemResponse::DirectoryCreated { .. }
        }
    ));

    // Read-only profile denies all mutations (create, mkdir, write, rename, delete).
    let mut read_only = create_only;
    read_only
        .allowed_actions
        .remove(&SessionAction::CreateFiles);
    fixture
        .server
        .put_profile(&fixture.admin, Some(4), read_only)
        .await
        .unwrap();
    for denied in [
        mk("new.txt", FilesystemOperation::Create { bytes: vec![] }),
        mk("new-dir", FilesystemOperation::Mkdir),
        mk(
            "docs/b.txt",
            FilesystemOperation::Write {
                bytes: vec![],
                expected_version: moved.version.clone(),
            },
        ),
        mk(
            "docs/b.txt",
            FilesystemOperation::Rename {
                destination: "docs/c.txt".into(),
                expected_version: moved.version.clone(),
            },
        ),
        mk(
            "docs/b.txt",
            FilesystemOperation::Delete {
                expected_version: moved.version.clone(),
            },
        ),
    ] {
        assert_eq!(post_status(&fixture, &denied).await, StatusCode::FORBIDDEN);
    }

    // Restore full grants and delete file + empty dir.
    fixture
        .server
        .put_profile(&fixture.admin, Some(5), fixture.profile.clone())
        .await
        .unwrap();
    let del_file = mk(
        "docs/b.txt",
        FilesystemOperation::Delete {
            expected_version: moved.version,
        },
    );
    submit_http(&fixture, &del_file).await;
    assert_eq!(
        completed(&fixture, &del_file).await,
        FilesystemOutcome::Success {
            response: FilesystemResponse::Deleted
        }
    );
    let stat_empty = mk("docs", FilesystemOperation::Stat);
    submit_http(&fixture, &stat_empty).await;
    let FilesystemOutcome::Success {
        response: FilesystemResponse::Stat { entry: empty_stat },
    } = completed(&fixture, &stat_empty).await
    else {
        panic!("stat empty dir");
    };
    let del_dir = mk(
        "docs",
        FilesystemOperation::Delete {
            expected_version: empty_stat.version,
        },
    );
    submit_http(&fixture, &del_dir).await;
    assert_eq!(
        completed(&fixture, &del_dir).await,
        FilesystemOutcome::Success {
            response: FilesystemResponse::Deleted
        }
    );
    assert!(!workspace.join("docs").exists());

    control.stop.send(true).unwrap();
    control.task.take().unwrap().await.unwrap().unwrap();
    assert_eq!(manager.session_count().await, 0);
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn stopped_session_allows_read_only_browsing_and_rejects_mutations_or_disconnect() {
    let root = tempfile::tempdir_in("/dev/shm").unwrap();
    let workspace = root.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    let mut fixture = Fixture::new().await;
    fixture.profile.workspace_roots = vec![workspace.to_string_lossy().into_owned()];
    fixture.profile.allowed_actions.extend([
        SessionAction::BrowseFiles,
        SessionAction::CreateFiles,
        SessionAction::WriteFiles,
        SessionAction::DeleteFiles,
    ]);
    fixture
        .server
        .put_profile(&fixture.admin, Some(1), fixture.profile.clone())
        .await
        .unwrap();
    let runner = fixture.enroll("files-stopped").await;
    let (mut control, manager) =
        launch(&fixture, &runner.id, runner.connector(), root.path()).await;
    let mut start = fixture.start();
    start.request.workspace = workspace.to_string_lossy().into_owned();
    let session_id = start.request.session_id;
    fixture
        .server
        .start_session(&fixture.admin, &runner.id, start)
        .await
        .unwrap();

    let mk = |path: &str, operation: FilesystemOperation| FilesystemRequest {
        request_id: RequestId::new(),
        actor_id: fixture.admin.actor_id,
        session_id,
        root_id: "workspace".into(),
        path: path.into(),
        operation,
    };

    let create_req = mk(
        "retained.txt",
        FilesystemOperation::Create {
            bytes: b"still readable".to_vec(),
        },
    );
    submit_http(&fixture, &create_req).await;
    assert!(matches!(
        completed(&fixture, &create_req).await,
        FilesystemOutcome::Success {
            response: FilesystemResponse::Created { .. }
        }
    ));

    // Terminate the session and wait until Gatehouse marks it stopped.
    fixture
        .server
        .command(
            &fixture.admin,
            CommandEnvelope {
                command_id: CommandId::new(),
                session_id,
                actor_id: fixture.admin.actor_id,
                command: HarnessCommand::Terminate,
            },
        )
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let status = fixture
                .server
                .session(&fixture.admin, &session_id.to_string())
                .await
                .unwrap()
                .value
                .status;
            if status == "stopped" && manager.session_count().await == 0 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();

    // Read-only browse succeeds on the stopped session with explicit stopped capabilities.
    let caps = mk("", FilesystemOperation::Capabilities);
    submit_http(&fixture, &caps).await;
    assert!(matches!(
        completed(&fixture, &caps).await,
        FilesystemOutcome::Success {
            response: FilesystemResponse::Capabilities {
                is_read_supported: true,
                is_create_supported: false,
                is_write_supported: false,
                is_mkdir_supported: false,
                is_rename_supported: false,
                is_delete_supported: false,
                is_session_stopped: true,
                ..
            }
        }
    ));
    let read_req = mk(
        "retained.txt",
        FilesystemOperation::Read {
            offset: 0,
            length: 64,
        },
    );
    submit_http(&fixture, &read_req).await;
    let FilesystemOutcome::Success {
        response: FilesystemResponse::Read { bytes, version, .. },
    } = completed(&fixture, &read_req).await
    else {
        panic!("read on stopped session");
    };
    assert_eq!(bytes, b"still readable");

    // Every mutation on the stopped session is rejected with HTTP 410 Gone.
    for mutation in [
        mk("new.txt", FilesystemOperation::Create { bytes: vec![1] }),
        mk("new-dir", FilesystemOperation::Mkdir),
        mk(
            "retained.txt",
            FilesystemOperation::Write {
                bytes: vec![1],
                expected_version: version.clone(),
            },
        ),
        mk(
            "retained.txt",
            FilesystemOperation::Rename {
                destination: "moved.txt".into(),
                expected_version: version.clone(),
            },
        ),
        mk(
            "retained.txt",
            FilesystemOperation::Delete {
                expected_version: version,
            },
        ),
    ] {
        assert_eq!(post_status(&fixture, &mutation).await, StatusCode::GONE);
    }

    // Disconnecting the orchestrator makes stopped-session browse return HTTP 410 Gone.
    control.stop.send(true).unwrap();
    control.task.take().unwrap().await.unwrap().unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if post_status(&fixture, &mk("", FilesystemOperation::Capabilities)).await
                == StatusCode::GONE
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
}
