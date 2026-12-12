use std::collections::BTreeSet;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::sync::Arc;

use gatehouse_wire::{
    ActorId, ApprovalPolicy, CommandId, ExecutionTarget, FilesystemOperation, FilesystemRequest,
    FilesystemResponse, HarnessKind, HarnessOptions, ProfileId, RequestId, SessionAction,
    SessionId, StartSessionEnvelope, StartSessionRequest,
};
use orch_core::{BackendRegistry, CoreError, PolicyBuilder, SessionManager};
use orch_driver::DriverRegistry;
use orch_filesystem::{FileOwner, FilesystemAuthorizer, FilesystemError, LocalFilesystem};
use orch_podman::{ContainerIdentityMapping, PodmanBackend, PodmanBackendConfig};
use orch_runtime::{
    BackendKind, ExecutionBackend, HostIdentity, LaunchSpec, ResourceLimits, RuntimeError,
    RuntimeIdentity,
};
use orch_runtime_local::{LocalBackend, LocalBackendConfig};
use orch_testkit::{ScriptedBackend, StubDriver};

struct AllowActor(ActorId);

impl FilesystemAuthorizer for AllowActor {
    fn ensure_authorized(&self, request: &FilesystemRequest) -> Result<(), FilesystemError> {
        if request.actor_id == self.0 {
            Ok(())
        } else {
            Err(FilesystemError::Unauthorized)
        }
    }
}

fn fs_request(
    actor_id: ActorId,
    session_id: SessionId,
    path: &str,
    operation: FilesystemOperation,
) -> FilesystemRequest {
    FilesystemRequest {
        request_id: RequestId::new(),
        actor_id,
        session_id,
        root_id: "workspace".into(),
        path: path.into(),
        operation,
    }
}

fn open_fs(
    workspace: &Path,
    staging: &Path,
    session: SessionId,
    owner: FileOwner,
) -> LocalFilesystem {
    LocalFilesystem::new_with_staging_for_owner(
        workspace,
        session,
        "workspace".into(),
        true,
        staging,
        owner,
    )
    .unwrap()
    .with_writes(staging, true)
    .unwrap()
}

async fn run_child_shell(
    backend: &LocalBackend,
    workspace: &Path,
    identity: RuntimeIdentity,
    script: String,
) {
    let mut spec = LaunchSpec::new("/bin/sh", workspace, workspace);
    spec.identity = identity;
    spec.environment
        .insert_plain("PATH", "/usr/bin:/bin")
        .unwrap();
    spec.arguments = vec!["-c".into(), script];
    let child = backend.spawn(spec).await.unwrap();
    assert!(child.wait().await.unwrap().is_success);
}

#[tokio::test]
async fn dedicated_user_upload_ownership_and_unprivileged_child_access() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace");
    let staging = dir.path().join("control");
    std::fs::create_dir(&workspace).unwrap();
    std::fs::create_dir(&staging).unwrap();
    std::fs::set_permissions(&staging, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(workspace.join("sentinel.txt"), "daemon-owned").unwrap();

    let current = FileOwner::current();
    let actor = ActorId::new();
    let auth = AllowActor(actor);
    let session = SessionId::new();

    if current.uid == 0 {
        verify_privileged_dedicated_child(dir.path(), &workspace, &staging, &auth, actor, session)
            .await;
    } else {
        verify_unprivileged_distinct_gating(&workspace, &staging, &auth, actor, session, current)
            .await;
        verify_unprivileged_child_access(&workspace, &staging, &auth, actor, session).await;
    }
    assert_eq!(std::fs::read_dir(&staging).unwrap().count(), 0);
}

async fn verify_privileged_dedicated_child(
    root: &Path,
    workspace: &Path,
    staging: &Path,
    auth: &AllowActor,
    actor: ActorId,
    session: SessionId,
) {
    // Dedicated unprivileged user must traverse the workspace without changing workspace owner.
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::set_permissions(workspace, std::fs::Permissions::from_mode(0o755)).unwrap();
    let target_user = 65_534;
    let target_group = 65_534;
    let backend = LocalBackend::new(LocalBackendConfig {
        is_current_identity_allowed: false,
        is_root_allowed: false,
        allowed_uids: BTreeSet::from([target_user]),
        allowed_gids: BTreeSet::from([target_group]),
    });
    let identity = RuntimeIdentity::Unix {
        uid: target_user,
        gid: target_group,
        supplementary_groups: Vec::new(),
    };
    let host = backend.host_identity(&identity).await.unwrap().unwrap();
    assert_eq!(
        host,
        HostIdentity {
            uid: target_user,
            gid: target_group,
        }
    );

    let fs = open_fs(
        workspace,
        staging,
        session,
        FileOwner {
            uid: host.uid,
            gid: host.gid,
        },
    );
    let create = fs_request(
        actor,
        session,
        "uploaded.txt",
        FilesystemOperation::Create {
            bytes: b"from-ui".to_vec(),
        },
    );
    fs.execute(auth, &create).unwrap();
    let uploaded_meta = std::fs::metadata(workspace.join("uploaded.txt")).unwrap();
    assert_eq!(
        (uploaded_meta.uid(), uploaded_meta.gid()),
        (target_user, target_group)
    );
    // Workspace root and preexisting files must keep their original owner.
    assert_eq!(std::fs::metadata(workspace).unwrap().uid(), 0);
    assert_eq!(
        std::fs::metadata(workspace.join("sentinel.txt"))
            .unwrap()
            .uid(),
        0
    );

    let script = format!(
        "test \"$(id -u)\" = \"{target_user}\" && test \"$(cat uploaded.txt)\" = \"from-ui\" && printf 'child-edit' > uploaded.txt && ! ls '{}' >/dev/null 2>&1",
        staging.display()
    );
    run_child_shell(&backend, workspace, identity, script).await;

    let read = fs_request(
        actor,
        session,
        "uploaded.txt",
        FilesystemOperation::Read {
            offset: 0,
            length: 64,
        },
    );
    let FilesystemResponse::Read { bytes, version, .. } = fs.execute(auth, &read).unwrap() else {
        panic!("read");
    };
    assert_eq!(bytes, b"child-edit");

    let write = fs_request(
        actor,
        session,
        "uploaded.txt",
        FilesystemOperation::Write {
            bytes: b"ui-edit".to_vec(),
            expected_version: version,
        },
    );
    fs.execute(auth, &write).unwrap();
    let replaced_meta = std::fs::metadata(workspace.join("uploaded.txt")).unwrap();
    assert_eq!(
        (replaced_meta.uid(), replaced_meta.gid()),
        (target_user, target_group)
    );
}

async fn verify_unprivileged_distinct_gating(
    workspace: &Path,
    staging: &Path,
    auth: &AllowActor,
    actor: ActorId,
    session: SessionId,
    current: FileOwner,
) {
    let distinct_user = current.uid.saturating_add(1);
    let distinct_group = current.gid.saturating_add(1);
    let backend = LocalBackend::new(LocalBackendConfig {
        is_current_identity_allowed: true,
        is_root_allowed: false,
        allowed_uids: BTreeSet::from([distinct_user]),
        allowed_gids: BTreeSet::from([distinct_group]),
    });
    let distinct_identity = RuntimeIdentity::Unix {
        uid: distinct_user,
        gid: distinct_group,
        supplementary_groups: Vec::new(),
    };
    let host = backend
        .host_identity(&distinct_identity)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        host,
        HostIdentity {
            uid: distinct_user,
            gid: distinct_group,
        }
    );

    let fs = open_fs(
        workspace,
        staging,
        session,
        FileOwner {
            uid: host.uid,
            gid: host.gid,
        },
    );
    let caps = fs
        .execute(
            auth,
            &fs_request(actor, session, "", FilesystemOperation::Capabilities),
        )
        .unwrap();
    assert!(matches!(
        caps,
        FilesystemResponse::Capabilities {
            is_read_supported: true,
            is_create_supported: false,
            is_write_supported: false,
            ..
        }
    ));
    let create = fs_request(
        actor,
        session,
        "blocked.txt",
        FilesystemOperation::Create {
            bytes: b"nope".to_vec(),
        },
    );
    assert!(matches!(
        fs.execute(auth, &create),
        Err(FilesystemError::Unsupported)
    ));
    assert!(!workspace.join("blocked.txt").exists());
}

async fn verify_unprivileged_child_access(
    workspace: &Path,
    staging: &Path,
    auth: &AllowActor,
    actor: ActorId,
    session: SessionId,
) {
    let backend = LocalBackend::new(LocalBackendConfig::default());
    let host = backend
        .host_identity(&RuntimeIdentity::Current)
        .await
        .unwrap()
        .unwrap();
    let fs = open_fs(
        workspace,
        staging,
        session,
        FileOwner {
            uid: host.uid,
            gid: host.gid,
        },
    );
    let create = fs_request(
        actor,
        session,
        "uploaded.txt",
        FilesystemOperation::Create {
            bytes: b"from-ui".to_vec(),
        },
    );
    fs.execute(auth, &create).unwrap();
    run_child_shell(
        &backend,
        workspace,
        RuntimeIdentity::Current,
        "test \"$(cat uploaded.txt)\" = \"from-ui\" && printf 'child-edit' > uploaded.txt".into(),
    )
    .await;
    assert_eq!(
        std::fs::read_to_string(workspace.join("uploaded.txt")).unwrap(),
        "child-edit"
    );
}

fn container_actions() -> BTreeSet<SessionAction> {
    BTreeSet::from([
        SessionAction::Start,
        SessionAction::BrowseFiles,
        SessionAction::CreateFiles,
        SessionAction::WriteFiles,
        SessionAction::Terminate,
    ])
}

#[tokio::test]
async fn session_manager_disables_create_for_unverified_container_mappings() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    std::fs::write(workspace.join("note.txt"), "readable").unwrap();

    let profile_id = ProfileId::new();
    let owner_id = ActorId::new();
    let session_id = SessionId::new();
    let image = format!("registry.example.test/agent@sha256:{}", "a".repeat(64));
    let current = FileOwner::current();

    let policy = PolicyBuilder::new([workspace.clone()])
        .unwrap()
        .allowed_profiles([profile_id])
        .allowed_backends([BackendKind::Docker])
        .allowed_images([image.clone()])
        .allowed_actions(container_actions())
        .build()
        .unwrap();
    let mut drivers = DriverRegistry::new();
    drivers
        .register(Arc::new(StubDriver::new(HarnessKind::Claude)))
        .unwrap();
    let mut backends = BackendRegistry::new();
    // Scripted Docker backend has no verified host identity mapping by default.
    backends
        .register(Arc::new(ScriptedBackend::new(BackendKind::Docker, [])))
        .unwrap();
    let manager =
        SessionManager::new(policy, drivers, backends, dir.path().join("sessions")).unwrap();
    manager
        .start(StartSessionEnvelope {
            idempotency_key: CommandId::new(),
            actor_id: owner_id,
            request: StartSessionRequest {
                session_id,
                profile_id,
                owner_id,
                harness: HarnessKind::Claude,
                execution: ExecutionTarget::Docker {
                    image,
                    uid: current.uid,
                    gid: current.gid,
                },
                workspace: workspace.to_string_lossy().into_owned(),
                allowed_actions: container_actions(),
                options: HarnessOptions {
                    approval_policy: ApprovalPolicy::OnRequest,
                    ..HarnessOptions::default()
                },
                assets: Vec::new(),
            },
        })
        .await
        .unwrap();

    let capabilities = manager
        .filesystem(fs_request(
            owner_id,
            session_id,
            "",
            FilesystemOperation::Capabilities,
        ))
        .await
        .unwrap();
    assert!(matches!(
        capabilities,
        FilesystemResponse::Capabilities {
            is_read_supported: true,
            is_create_supported: false,
            is_write_supported: false,
            ..
        }
    ));
    let read = manager
        .filesystem(fs_request(
            owner_id,
            session_id,
            "note.txt",
            FilesystemOperation::Read {
                offset: 0,
                length: 32,
            },
        ))
        .await
        .unwrap();
    assert!(matches!(read, FilesystemResponse::Read { bytes, .. } if bytes == b"readable"));
    let create = fs_request(
        owner_id,
        session_id,
        "blocked.txt",
        FilesystemOperation::Create {
            bytes: b"nope".to_vec(),
        },
    );
    assert!(matches!(
        manager.filesystem(create).await,
        Err(CoreError::Filesystem(FilesystemError::Unsupported))
    ));
    assert!(!workspace.join("blocked.txt").exists());
}

#[tokio::test]
async fn rootless_podman_engine_mapping_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("podman-mock");
    std::fs::write(
        &script,
        "#!/bin/sh\n[ \"$1\" = info ] || exit 91\nprintf 'true false\\n'\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    let backend = PodmanBackend::new(PodmanBackendConfig {
        identity_mapping: ContainerIdentityMapping::Host,
        executable: script.to_string_lossy().into_owned(),
        state_directory: dir.path().to_path_buf(),
        outbound_network: "bridge".into(),
        default_limits: ResourceLimits::default(),
        tmpfs_bytes: 1_048_576,
    })
    .unwrap();
    let current = FileOwner::current();
    assert!(matches!(
        backend
            .host_identity(&RuntimeIdentity::Unix {
                uid: current.uid,
                gid: current.gid,
                supplementary_groups: Vec::new(),
            })
            .await,
        Err(RuntimeError::Unsupported(_))
    ));
}
