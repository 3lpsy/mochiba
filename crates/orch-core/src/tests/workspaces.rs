use super::*;
use crate::SessionServices;
use gatehouse_wire::WorkspaceBinding;

pub(super) fn managed(fixture: &Fixture) -> (StartSessionEnvelope, WorkspaceBinding) {
    let mut envelope = fixture.start();
    envelope.request.workspace = fixture
        .temporary
        .path()
        .join("workspace/.gatehouse-workspaces/project")
        .to_string_lossy()
        .into_owned();
    let binding = WorkspaceBinding {
        checkpoint_rules: None,
        workspace_id: "project".into(),
        placement_id: "placement".into(),
        generation: 1,
        actor_id: envelope.actor_id,
        profile_id: envelope.request.profile_id,
        session_id: envelope.request.session_id,
        conversation_id: envelope.request.session_id,
        path: envelope.request.workspace.clone(),
        storage_id: None,
        git: None,
        is_managed: true,
        is_create: true,
    };
    (envelope, binding)
}
#[tokio::test]
async fn managed_workspace_creates_once_and_retains_contents() {
    let fixture = Fixture::new(4);
    let (start, binding) = managed(&fixture);
    fixture
        .manager
        .start_with_services(
            start.clone(),
            SessionServices {
                workspace: Some(binding.clone()),
                ..SessionServices::default()
            },
        )
        .await
        .unwrap();
    fs::write(std::path::Path::new(&binding.path).join("kept.txt"), "keep").unwrap();
    let replay = fixture
        .manager
        .start_with_services(
            start,
            SessionServices {
                workspace: Some(binding.clone()),
                ..SessionServices::default()
            },
        )
        .await
        .unwrap();
    assert!(replay.is_replayed);
    assert_eq!(
        fs::read_to_string(std::path::Path::new(&binding.path).join("kept.txt")).unwrap(),
        "keep"
    );
}
#[tokio::test]
async fn ready_placement_never_recreates_a_missing_or_replaced_directory() {
    let fixture = Fixture::new(4);
    let (start, binding) = managed(&fixture);
    fixture
        .manager
        .start_with_services(
            start,
            SessionServices {
                workspace: Some(binding.clone()),
                ..SessionServices::default()
            },
        )
        .await
        .unwrap();
    fs::rename(&binding.path, format!("{}-old", binding.path)).unwrap();
    let mut next = fixture.start();
    next.request.workspace = binding.path.clone();
    let mut retained = binding.clone();
    retained.session_id = next.request.session_id;
    retained.is_create = false;
    assert!(
        fixture
            .manager
            .start_with_services(
                next.clone(),
                SessionServices {
                    workspace: Some(retained.clone()),
                    ..SessionServices::default()
                }
            )
            .await
            .is_err()
    );
    assert!(!std::path::Path::new(&binding.path).exists());
    fs::create_dir(&binding.path).unwrap();
    assert!(
        fixture
            .manager
            .start_with_services(
                next,
                SessionServices {
                    workspace: Some(retained),
                    ..SessionServices::default()
                }
            )
            .await
            .is_err()
    );
}
#[tokio::test]
async fn raw_managed_alias_and_preexisting_managed_directory_are_rejected() {
    let fixture = Fixture::new(4);
    let (mut start, binding) = managed(&fixture);
    fs::create_dir_all(&binding.path).unwrap();
    assert!(
        fixture
            .manager
            .start_with_services(
                start.clone(),
                SessionServices {
                    workspace: Some(binding.clone()),
                    ..SessionServices::default()
                }
            )
            .await
            .is_err()
    );
    assert!(fixture.manager.start(start.clone()).await.is_err());
    #[cfg(unix)]
    {
        let alias = fixture.temporary.path().join("workspace/alias");
        std::os::unix::fs::symlink(&binding.path, &alias).unwrap();
        start.request.workspace = alias.to_string_lossy().into_owned();
        assert!(fixture.manager.start(start).await.is_err());
    }
}

#[cfg(target_os = "linux")]
fn shared_manager(
    profile_id: ProfileId,
    shared_root: &std::path::Path,
) -> (tempfile::TempDir, SessionManager) {
    let temp = tempfile::tempdir().unwrap();
    let local_workspace = temp.path().join("workspace");
    fs::create_dir(&local_workspace).unwrap();
    let shared_map =
        std::collections::BTreeMap::from([("team-nfs".into(), shared_root.to_path_buf())]);
    let driver = Arc::new(StubDriver::new(HarnessKind::Claude));
    let mut drivers = DriverRegistry::new();
    drivers.register(driver).unwrap();
    let mut backends = BackendRegistry::new();
    backends
        .register(Arc::new(ScriptedBackend::new(BackendKind::Local, [])))
        .unwrap();
    let policy = PolicyBuilder::new([local_workspace])
        .unwrap()
        .allowed_profiles([profile_id])
        .shared_storage_roots(&shared_map)
        .unwrap()
        .build()
        .unwrap();
    let manager =
        SessionManager::new(policy, drivers, backends, temp.path().join("sessions")).unwrap();
    (temp, manager)
}

#[cfg(target_os = "linux")]
fn shared_start(
    actor_id: ActorId,
    profile_id: ProfileId,
    session_id: SessionId,
    workspace: &str,
) -> StartSessionEnvelope {
    StartSessionEnvelope {
        actor_id,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id,
            owner_id: actor_id,
            profile_id,
            harness: HarnessKind::Claude,
            workspace: workspace.into(),
            execution: ExecutionTarget::Local {
                identity: SessionIdentity::Daemon,
            },
            options: HarnessOptions::default(),
            assets: Vec::new(),
            allowed_actions: [
                SessionAction::Start,
                SessionAction::SendInput,
                SessionAction::Observe,
                SessionAction::RespondApproval,
                SessionAction::Interrupt,
                SessionAction::Terminate,
            ]
            .into(),
        },
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn shared_storage_marker_survives_handoff_and_fences_stale_generation() {
    let shared_dir = tempfile::tempdir().unwrap();
    let shared_root = fs::canonicalize(shared_dir.path()).unwrap();
    let actor_id = ActorId::new();
    let profile_id = ProfileId::new();
    let (_temp_a, manager_a) = shared_manager(profile_id, &shared_root);
    let (_temp_b, manager_b) = shared_manager(profile_id, &shared_root);

    let ws_path = shared_root
        .join(".gatehouse-workspaces/shared-ws")
        .to_string_lossy()
        .into_owned();

    // Unmanaged raw path inside a shared storage root is rejected.
    let raw = shared_start(
        actor_id,
        profile_id,
        SessionId::new(),
        &shared_root.to_string_lossy(),
    );
    assert!(manager_a.start(raw).await.is_err());

    let s1 = SessionId::new();
    let b1 = WorkspaceBinding {
        workspace_id: "shared-ws".into(),
        placement_id: "place-shared".into(),
        generation: 1,
        actor_id,
        profile_id,
        session_id: s1,
        conversation_id: s1,
        path: ws_path.clone(),
        storage_id: Some("team-nfs".into()),
        git: None,
        checkpoint_rules: None,
        is_managed: true,
        is_create: true,
    };
    manager_a
        .start_with_services(
            shared_start(actor_id, profile_id, s1, &ws_path),
            SessionServices {
                workspace: Some(b1.clone()),
                ..SessionServices::default()
            },
        )
        .await
        .unwrap();
    fs::write(std::path::Path::new(&ws_path).join("state.txt"), "from-a").unwrap();

    // Orchestrator B (with its own local .control dir) adopts generation 2 via the shared marker.
    let s2 = SessionId::new();
    let b2 = WorkspaceBinding {
        generation: 2,
        session_id: s2,
        conversation_id: s2,
        is_create: false,
        ..b1.clone()
    };
    manager_b
        .start_with_services(
            shared_start(actor_id, profile_id, s2, &ws_path),
            SessionServices {
                workspace: Some(b2),
                ..SessionServices::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        fs::read_to_string(std::path::Path::new(&ws_path).join("state.txt")).unwrap(),
        "from-a"
    );

    // Stale generation 1 on Orchestrator A is now fenced by the shared marker.
    let s3 = SessionId::new();
    let stale = WorkspaceBinding {
        generation: 1,
        session_id: s3,
        conversation_id: s3,
        is_create: false,
        ..b1
    };
    assert!(
        manager_a
            .start_with_services(
                shared_start(actor_id, profile_id, s3, &ws_path),
                SessionServices {
                    workspace: Some(stale),
                    ..SessionServices::default()
                },
            )
            .await
            .is_err()
    );
}
