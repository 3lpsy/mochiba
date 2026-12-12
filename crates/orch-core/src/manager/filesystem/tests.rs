use super::prepare::resolve_file_owner;
use crate::CoreError;
use gatehouse_wire::{
    ActorId, ExecutionTarget, FilesystemOperation, FilesystemRequest, FilesystemResponse,
    RequestId, SessionId, SessionIdentity,
};
use orch_filesystem::{FileOwner, FilesystemAuthorizer, FilesystemError, LocalFilesystem};
use orch_runtime::BackendKind;
use orch_testkit::ScriptedBackend;

struct Allowed;
impl FilesystemAuthorizer for Allowed {
    fn ensure_authorized(&self, _: &FilesystemRequest) -> Result<(), FilesystemError> {
        Ok(())
    }
}

fn cap_request(session: SessionId) -> FilesystemRequest {
    FilesystemRequest {
        request_id: RequestId::new(),
        actor_id: ActorId::new(),
        session_id: session,
        root_id: "workspace".into(),
        path: String::new(),
        operation: FilesystemOperation::Capabilities,
    }
}

#[tokio::test]
async fn resolve_file_owner_uses_verified_backend_mapping_and_rejects_unverified_containers() {
    let local_backend = ScriptedBackend::new(BackendKind::Local, []);
    let current = FileOwner::current();
    assert_eq!(
        resolve_file_owner(
            &ExecutionTarget::Local {
                identity: SessionIdentity::Daemon,
            },
            &local_backend,
        )
        .await
        .unwrap(),
        Some(current)
    );
    let distinct = ExecutionTarget::Local {
        identity: SessionIdentity::Unix {
            uid: current.uid.saturating_add(1),
            gid: current.gid.saturating_add(1),
            supplementary_groups: vec![],
        },
    };
    assert_eq!(
        resolve_file_owner(&distinct, &local_backend).await.unwrap(),
        Some(FileOwner {
            uid: current.uid.saturating_add(1),
            gid: current.gid.saturating_add(1),
        })
    );

    // Unverified container backends must never assume container UID == host UID.
    let image = format!("agent@sha256:{}", "a".repeat(64));
    for (kind, target) in [
        (
            BackendKind::Docker,
            ExecutionTarget::Docker {
                image: image.clone(),
                uid: current.uid,
                gid: current.gid,
            },
        ),
        (
            BackendKind::Podman,
            ExecutionTarget::Podman {
                image,
                uid: current.uid,
                gid: current.gid,
            },
        ),
    ] {
        let unverified = ScriptedBackend::new(kind, []);
        assert_eq!(
            resolve_file_owner(&target, &unverified).await.unwrap(),
            None
        );

        let verified = ScriptedBackend::new(kind, []).with_host_identity_mapping(true);
        assert_eq!(
            resolve_file_owner(&target, &verified).await.unwrap(),
            Some(current)
        );
    }

    assert!(matches!(
        resolve_file_owner(
            &ExecutionTarget::Firemage,
            &ScriptedBackend::new(BackendKind::Local, []),
        )
        .await,
        Err(CoreError::Unauthorized(_))
    ));
}

#[tokio::test]
async fn unverified_container_mapping_keeps_reads_and_disables_create_and_write() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("readme.txt"), "hello").unwrap();
    let session = SessionId::new();
    let current = FileOwner::current();
    let target = ExecutionTarget::Docker {
        image: format!("agent@sha256:{}", "b".repeat(64)),
        uid: current.uid,
        gid: current.gid,
    };
    let unverified = ScriptedBackend::new(BackendKind::Docker, []);
    let owner = resolve_file_owner(&target, &unverified).await.unwrap();
    assert!(owner.is_none());

    let filesystem =
        LocalFilesystem::new(root.path(), session, "workspace".into(), owner.is_some()).unwrap();
    let request = cap_request(session);
    assert!(matches!(
        filesystem.execute(&Allowed, &request).unwrap(),
        FilesystemResponse::Capabilities {
            is_read_supported: true,
            is_create_supported: false,
            is_write_supported: false,
            is_mkdir_supported: false,
            is_rename_supported: false,
            is_delete_supported: false,
            is_session_stopped: false,
            ..
        }
    ));
    assert!(matches!(
        filesystem
            .execute(
                &Allowed,
                &FilesystemRequest {
                    path: "readme.txt".into(),
                    operation: FilesystemOperation::Read {
                        offset: 0,
                        length: 32,
                    },
                    ..request.clone()
                },
            )
            .unwrap(),
        FilesystemResponse::Read { bytes, .. } if bytes == b"hello"
    ));
    for (path, operation) in [
        ("new-file", FilesystemOperation::Create { bytes: vec![1] }),
        (
            "readme.txt",
            FilesystemOperation::Write {
                bytes: vec![],
                expected_version: "version".into(),
            },
        ),
        ("new-dir", FilesystemOperation::Mkdir),
        (
            "readme.txt",
            FilesystemOperation::Rename {
                destination: "moved.txt".into(),
                expected_version: "version".into(),
            },
        ),
        (
            "readme.txt",
            FilesystemOperation::Delete {
                expected_version: "version".into(),
            },
        ),
    ] {
        assert!(matches!(
            filesystem.execute(
                &Allowed,
                &FilesystemRequest {
                    path: path.into(),
                    operation,
                    ..request.clone()
                },
            ),
            Err(FilesystemError::Unsupported)
        ));
    }
    assert!(!root.path().join("new-file").exists());
    assert!(!root.path().join("new-dir").exists());
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn terminated_session_retains_read_only_workspace_browsing_until_root_removed() {
    use gatehouse_wire::{
        ApprovalPolicy, CommandEnvelope, CommandId, HarnessCommand, HarnessKind, HarnessOptions,
        ProfileId, SessionAction, StartSessionEnvelope, StartSessionRequest,
    };
    use orch_driver::DriverRegistry;
    use orch_testkit::StubDriver;
    use std::collections::BTreeSet;
    use std::sync::Arc;

    let root = tempfile::tempdir().unwrap();
    let workspace = root.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    std::fs::write(workspace.join("retained.txt"), "after-stop").unwrap();

    let profile_id = ProfileId::new();
    let owner_id = ActorId::new();
    let session_id = SessionId::new();
    let actions = BTreeSet::from([
        SessionAction::Start,
        SessionAction::BrowseFiles,
        SessionAction::CreateFiles,
        SessionAction::WriteFiles,
        SessionAction::DeleteFiles,
        SessionAction::Terminate,
    ]);
    let policy = crate::PolicyBuilder::new([workspace.clone()])
        .unwrap()
        .allowed_profiles([profile_id])
        .allowed_actions(actions.clone())
        .build()
        .unwrap();
    let mut drivers = DriverRegistry::new();
    drivers
        .register(Arc::new(StubDriver::new(HarnessKind::Claude)))
        .unwrap();
    let mut backends = crate::BackendRegistry::new();
    backends
        .register(Arc::new(ScriptedBackend::new(BackendKind::Local, [])))
        .unwrap();
    let manager =
        crate::SessionManager::new(policy, drivers, backends, root.path().join("sessions"))
            .unwrap();
    manager
        .start(StartSessionEnvelope {
            idempotency_key: CommandId::new(),
            actor_id: owner_id,
            request: StartSessionRequest {
                session_id,
                profile_id,
                owner_id,
                harness: HarnessKind::Claude,
                execution: ExecutionTarget::Local {
                    identity: SessionIdentity::Daemon,
                },
                workspace: workspace.to_string_lossy().into_owned(),
                allowed_actions: actions,
                options: HarnessOptions {
                    approval_policy: ApprovalPolicy::OnRequest,
                    ..HarnessOptions::default()
                },
                assets: Vec::new(),
            },
        })
        .await
        .unwrap();
    manager
        .send_command(CommandEnvelope {
            command_id: CommandId::new(),
            session_id,
            actor_id: owner_id,
            command: HarnessCommand::Terminate,
        })
        .await
        .unwrap();
    assert_eq!(manager.session_count().await, 0);

    let caps = manager
        .filesystem(FilesystemRequest {
            request_id: RequestId::new(),
            actor_id: owner_id,
            session_id,
            root_id: "workspace".into(),
            path: String::new(),
            operation: FilesystemOperation::Capabilities,
        })
        .await
        .unwrap();
    assert!(matches!(
        caps,
        FilesystemResponse::Capabilities {
            is_read_supported: true,
            is_create_supported: false,
            is_write_supported: false,
            is_mkdir_supported: false,
            is_rename_supported: false,
            is_delete_supported: false,
            is_session_stopped: true,
            ..
        }
    ));
    let read = manager
        .filesystem(FilesystemRequest {
            request_id: RequestId::new(),
            actor_id: owner_id,
            session_id,
            root_id: "workspace".into(),
            path: "retained.txt".into(),
            operation: FilesystemOperation::Read {
                offset: 0,
                length: 64,
            },
        })
        .await
        .unwrap();
    let FilesystemResponse::Read { bytes, version, .. } = read else {
        panic!("read");
    };
    assert_eq!(bytes, b"after-stop");

    for op in [
        FilesystemOperation::Create { bytes: vec![1] },
        FilesystemOperation::Mkdir,
        FilesystemOperation::Write {
            bytes: vec![1],
            expected_version: version.clone(),
        },
        FilesystemOperation::Rename {
            destination: "moved.txt".into(),
            expected_version: version.clone(),
        },
        FilesystemOperation::Delete {
            expected_version: version,
        },
    ] {
        assert!(matches!(
            manager
                .filesystem(FilesystemRequest {
                    request_id: RequestId::new(),
                    actor_id: owner_id,
                    session_id,
                    root_id: "workspace".into(),
                    path: "retained.txt".into(),
                    operation: op,
                })
                .await,
            Err(CoreError::Filesystem(FilesystemError::Unsupported))
        ));
    }

    std::fs::remove_dir_all(&workspace).unwrap();
    assert!(
        manager
            .filesystem(FilesystemRequest {
                request_id: RequestId::new(),
                actor_id: owner_id,
                session_id,
                root_id: "workspace".into(),
                path: String::new(),
                operation: FilesystemOperation::Capabilities,
            })
            .await
            .is_err()
    );
}

#[allow(clippy::too_many_lines)]
#[cfg(target_os = "linux")]
#[tokio::test]
async fn stage_attachment_pulls_multi_chunk_from_source_and_is_idempotent() {
    use gatehouse_wire::{
        ApprovalPolicy, CommandId, HarnessKind, HarnessOptions, ProfileId, SessionAction,
        StartSessionEnvelope, StartSessionRequest,
    };
    use orch_driver::DriverRegistry;
    use orch_testkit::StubDriver;
    use sha2::{Digest, Sha256};
    use std::collections::BTreeSet;
    use std::sync::Arc;

    struct MockSource {
        expected_session: SessionId,
        expected_attachment: RequestId,
        payload: Vec<u8>,
    }

    #[async_trait::async_trait]
    impl crate::SessionAttachmentSource for MockSource {
        async fn fetch_chunk(
            &self,
            session_id: SessionId,
            attachment_id: RequestId,
            offset: u64,
        ) -> Result<crate::SessionAttachmentChunk, CoreError> {
            assert_eq!(session_id, self.expected_session);
            assert_eq!(attachment_id, self.expected_attachment);
            let start = usize::try_from(offset).unwrap();
            let end = (start + 64 * 1024).min(self.payload.len());
            Ok(crate::SessionAttachmentChunk {
                chunk: self.payload[start..end].to_vec(),
                offset,
                total_size: self.payload.len() as u64,
            })
        }
    }

    let root = tempfile::tempdir().unwrap();
    let workspace = root.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();

    let profile_id = ProfileId::new();
    let owner_id = ActorId::new();
    let session_id = SessionId::new();
    let attachment_id = RequestId::new();
    let payload = vec![0x42u8; 200_000];
    let expected_sha256 = hex::encode(Sha256::digest(&payload));

    let actions = BTreeSet::from([
        SessionAction::Start,
        SessionAction::BrowseFiles,
        SessionAction::CreateFiles,
        SessionAction::Terminate,
    ]);
    let policy = crate::PolicyBuilder::new([workspace.clone()])
        .unwrap()
        .allowed_profiles([profile_id])
        .allowed_actions(actions.clone())
        .build()
        .unwrap();
    let mut drivers = DriverRegistry::new();
    drivers
        .register(Arc::new(StubDriver::new(HarnessKind::Claude)))
        .unwrap();
    let mut backends = crate::BackendRegistry::new();
    backends
        .register(Arc::new(ScriptedBackend::new(BackendKind::Local, [])))
        .unwrap();
    let manager =
        crate::SessionManager::new(policy, drivers, backends, root.path().join("sessions"))
            .unwrap()
            .with_session_attachments(Arc::new(MockSource {
                expected_session: session_id,
                expected_attachment: attachment_id,
                payload: payload.clone(),
            }));

    manager
        .start(StartSessionEnvelope {
            idempotency_key: CommandId::new(),
            actor_id: owner_id,
            request: StartSessionRequest {
                session_id,
                profile_id,
                owner_id,
                harness: HarnessKind::Claude,
                execution: ExecutionTarget::Local {
                    identity: SessionIdentity::Daemon,
                },
                workspace: workspace.to_string_lossy().into_owned(),
                allowed_actions: actions,
                options: HarnessOptions {
                    approval_policy: ApprovalPolicy::OnRequest,
                    ..HarnessOptions::default()
                },
                assets: Vec::new(),
            },
        })
        .await
        .unwrap();

    let target = ".mochiba-attachments/abcd1234-data.bin".to_owned();
    let op = FilesystemOperation::StageAttachment {
        attachment_id,
        target_path: target.clone(),
        expected_size: payload.len() as u64,
        expected_sha256: expected_sha256.clone(),
    };
    let response = manager
        .filesystem(FilesystemRequest {
            request_id: RequestId::new(),
            actor_id: owner_id,
            session_id,
            root_id: "workspace".into(),
            path: target.clone(),
            operation: op.clone(),
        })
        .await
        .unwrap();
    assert!(matches!(
        response,
        FilesystemResponse::AttachmentStaged { ref path, ref sha256, .. }
            if path == &target && sha256 == &expected_sha256
    ));
    assert_eq!(std::fs::read(workspace.join(&target)).unwrap(), payload);

    // Idempotent retry succeeds cleanly.
    let retry = manager
        .filesystem(FilesystemRequest {
            request_id: RequestId::new(),
            actor_id: owner_id,
            session_id,
            root_id: "workspace".into(),
            path: target.clone(),
            operation: op,
        })
        .await
        .unwrap();
    assert!(matches!(retry, FilesystemResponse::AttachmentStaged { .. }));
}
