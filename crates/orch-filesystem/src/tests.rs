use crate::{FilesystemAuthorizer, FilesystemError, LocalFilesystem};
use gatehouse_wire::{
    ActorId, FilesystemOperation, FilesystemRequest, FilesystemResponse, RequestId, SessionId,
};

struct Owner(ActorId);
impl FilesystemAuthorizer for Owner {
    fn ensure_authorized(&self, request: &FilesystemRequest) -> Result<(), FilesystemError> {
        if request.actor_id == self.0 {
            Ok(())
        } else {
            Err(FilesystemError::Unauthorized)
        }
    }
}

fn request(
    owner: &Owner,
    session_id: SessionId,
    path: &str,
    operation: FilesystemOperation,
) -> FilesystemRequest {
    FilesystemRequest {
        request_id: RequestId::new(),
        actor_id: owner.0,
        session_id,
        root_id: "workspace".into(),
        path: path.into(),
        operation,
    }
}

#[test]
fn creates_lists_and_reads_without_overwriting() {
    let dir = tempfile::tempdir_in("/dev/shm").unwrap();
    let session = SessionId::new();
    let owner = Owner(ActorId::new());
    let fs = LocalFilesystem::new(dir.path(), session, "workspace".into(), true).unwrap();
    for name in ["b", "a", "c"] {
        fs.execute(
            &owner,
            &request(
                &owner,
                session,
                name,
                FilesystemOperation::Create {
                    bytes: b"hello".to_vec(),
                },
            ),
        )
        .unwrap();
    }
    assert!(matches!(
        fs.execute(
            &owner,
            &request(
                &owner,
                session,
                "a",
                FilesystemOperation::Create { bytes: vec![] }
            )
        ),
        Err(FilesystemError::Conflict)
    ));
    let FilesystemResponse::List { entries, next } = fs
        .execute(
            &owner,
            &request(
                &owner,
                session,
                "",
                FilesystemOperation::List {
                    after: None,
                    limit: 2,
                },
            ),
        )
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(
        entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
        ["a", "b"]
    );
    assert_eq!(next.as_deref(), Some("b"));
    let FilesystemResponse::Read { bytes, is_eof, .. } = fs
        .execute(
            &owner,
            &request(
                &owner,
                session,
                "a",
                FilesystemOperation::Read {
                    offset: 1,
                    length: 3,
                },
            ),
        )
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(bytes, b"ell");
    assert!(!is_eof);
}

#[test]
fn denies_other_actors_sessions_and_roots() {
    let dir = tempfile::tempdir_in("/dev/shm").unwrap();
    let session = SessionId::new();
    let owner = Owner(ActorId::new());
    let fs = LocalFilesystem::new(dir.path(), session, "workspace".into(), false).unwrap();
    let mut req = request(&owner, session, "", FilesystemOperation::Stat);
    req.actor_id = ActorId::new();
    assert!(matches!(
        fs.execute(&owner, &req),
        Err(FilesystemError::Unauthorized)
    ));
    req.actor_id = owner.0;
    req.session_id = SessionId::new();
    assert!(matches!(
        fs.execute(&owner, &req),
        Err(FilesystemError::Unauthorized)
    ));
    req.session_id = session;
    req.root_id = "secret".into();
    assert!(matches!(
        fs.execute(&owner, &req),
        Err(FilesystemError::Unauthorized)
    ));
}

#[test]
fn rejects_traversal_symlinks_hardlinks_and_special_files() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir_in("/dev/shm").unwrap();
    let outside = tempfile::tempdir_in("/dev/shm").unwrap();
    std::fs::write(outside.path().join("secret"), "hidden").unwrap();
    symlink(outside.path(), dir.path().join("escape")).unwrap();
    std::fs::hard_link(outside.path().join("secret"), dir.path().join("hardlink")).unwrap();
    let _socket = std::os::unix::net::UnixListener::bind(dir.path().join("socket")).unwrap();
    let session = SessionId::new();
    let owner = Owner(ActorId::new());
    let fs = LocalFilesystem::new(dir.path(), session, "workspace".into(), true).unwrap();
    for path in [
        "../secret",
        "/etc/passwd",
        "escape/secret",
        "hardlink",
        "socket",
        "a/./b",
        "a//b",
    ] {
        assert!(
            fs.execute(
                &owner,
                &request(
                    &owner,
                    session,
                    path,
                    FilesystemOperation::Read {
                        offset: 0,
                        length: 32
                    }
                )
            )
            .is_err(),
            "{path}"
        );
    }
    assert!(
        fs.execute(
            &owner,
            &request(
                &owner,
                session,
                "escape/new",
                FilesystemOperation::Create { bytes: vec![1] }
            )
        )
        .is_err()
    );
    assert!(!outside.path().join("new").exists());
}

#[test]
fn pinned_root_survives_path_replacement_and_hides_private_entries() {
    let parent = tempfile::tempdir_in("/dev/shm").unwrap();
    let root = parent.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("file"), "original").unwrap();
    std::fs::write(root.join(".env"), "secret").unwrap();
    let session = SessionId::new();
    let owner = Owner(ActorId::new());
    let fs = LocalFilesystem::new(&root, session, "workspace".into(), false).unwrap();
    std::fs::rename(&root, parent.path().join("old")).unwrap();
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("file"), "replacement").unwrap();
    let FilesystemResponse::Read { bytes, .. } = fs
        .execute(
            &owner,
            &request(
                &owner,
                session,
                "file",
                FilesystemOperation::Read {
                    offset: 0,
                    length: 64,
                },
            ),
        )
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(bytes, b"original");
    assert!(
        fs.execute(
            &owner,
            &request(&owner, session, ".env", FilesystemOperation::Stat)
        )
        .is_err()
    );
    let FilesystemResponse::List { entries, .. } = fs
        .execute(
            &owner,
            &request(
                &owner,
                session,
                "",
                FilesystemOperation::List {
                    after: None,
                    limit: 10,
                },
            ),
        )
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "file");
}

#[test]
fn private_staging_creates_atomically_on_the_real_temporary_filesystem() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path().join("workspace");
    let staging = directory.path().join("control");
    std::fs::create_dir(&workspace).unwrap();
    std::fs::create_dir(&staging).unwrap();
    std::fs::set_permissions(&staging, std::fs::Permissions::from_mode(0o700)).unwrap();
    let session = SessionId::new();
    let owner = Owner(ActorId::new());
    let fs =
        LocalFilesystem::new_with_staging(&workspace, session, "workspace".into(), true, &staging)
            .unwrap();
    let content = vec![42; 64 * 1024];
    let create = request(
        &owner,
        session,
        "uploaded.bin",
        FilesystemOperation::Create {
            bytes: content.clone(),
        },
    );
    assert!(matches!(
        fs.execute(&owner, &create).unwrap(),
        FilesystemResponse::Created { .. }
    ));
    assert_eq!(
        std::fs::read(workspace.join("uploaded.bin")).unwrap(),
        content
    );
    assert!(matches!(
        fs.execute(&owner, &create),
        Err(FilesystemError::Conflict)
    ));
    let outside = directory.path().join("outside");
    std::fs::write(&outside, "preserve").unwrap();
    symlink(&outside, workspace.join("linked")).unwrap();
    assert!(
        fs.execute(
            &owner,
            &request(
                &owner,
                session,
                "linked",
                FilesystemOperation::Create {
                    bytes: b"changed".to_vec()
                }
            )
        )
        .is_err()
    );
    assert_eq!(std::fs::read_to_string(outside).unwrap(), "preserve");
    assert_eq!(std::fs::read_dir(staging).unwrap().count(), 0);
    assert!(
        matches!(fs.execute(&owner,&request(&owner,session,"uploaded.bin",FilesystemOperation::Read {offset:0,length:16})).unwrap(), FilesystemResponse::Read {bytes,..} if bytes == vec![42;16])
    );
}

#[test]
fn staging_requires_a_private_daemon_directory() {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir().unwrap();
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(
        crate::staging::PrivateStaging::new(directory.path()),
        Err(FilesystemError::Unauthorized)
    ));
}

#[test]
fn editor_creates_empty_files_and_replaces_only_the_version_it_read() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let control = tempfile::tempdir().unwrap();
    std::fs::set_permissions(control.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let owner = Owner(ActorId::new());
    let session = SessionId::new();
    let fs = LocalFilesystem::new_with_staging(
        root.path(),
        session,
        "workspace".into(),
        true,
        control.path(),
    )
    .unwrap()
    .with_writes(control.path(), true)
    .unwrap();
    let created = fs
        .execute(
            &owner,
            &request(
                &owner,
                session,
                "empty",
                FilesystemOperation::Create { bytes: vec![] },
            ),
        )
        .unwrap();
    assert!(matches!(created,FilesystemResponse::Created {entry} if entry.size == 0));
    std::fs::set_permissions(
        root.path().join("empty"),
        std::fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    let FilesystemResponse::Read { version, .. } = fs
        .execute(
            &owner,
            &request(
                &owner,
                session,
                "empty",
                FilesystemOperation::Read {
                    offset: 0,
                    length: 64,
                },
            ),
        )
        .unwrap()
    else {
        panic!("read")
    };
    let write = request(
        &owner,
        session,
        "empty",
        FilesystemOperation::Write {
            bytes: b"saved".to_vec(),
            expected_version: version,
        },
    );
    assert!(
        matches!(fs.execute(&owner,&write).unwrap(),FilesystemResponse::Written {entry} if entry.size == 5)
    );
    assert_eq!(std::fs::read(root.path().join("empty")).unwrap(), b"saved");
    assert_eq!(
        std::fs::metadata(root.path().join("empty"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    assert!(matches!(
        fs.execute(&owner, &write),
        Err(FilesystemError::Conflict)
    ));
    assert_eq!(std::fs::read(root.path().join("empty")).unwrap(), b"saved");
    assert_eq!(std::fs::read_dir(control.path()).unwrap().count(), 0);
}

#[test]
fn editor_refuses_links_and_does_not_modify_an_outside_inode() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let root = tempfile::tempdir().unwrap();
    let control = tempfile::tempdir().unwrap();
    std::fs::set_permissions(control.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let outside = control.path().join("outside");
    std::fs::write(&outside, b"private").unwrap();
    std::fs::hard_link(&outside, root.path().join("hard")).unwrap();
    symlink(&outside, root.path().join("symbolic")).unwrap();
    let owner = Owner(ActorId::new());
    let session = SessionId::new();
    let fs = LocalFilesystem::new(root.path(), session, "workspace".into(), false)
        .unwrap()
        .with_writes(control.path(), true)
        .unwrap();
    for path in ["hard", "symbolic", "../outside"] {
        assert!(
            fs.execute(
                &owner,
                &request(
                    &owner,
                    session,
                    path,
                    FilesystemOperation::Write {
                        bytes: b"replace".to_vec(),
                        expected_version: "stale".into()
                    }
                )
            )
            .is_err()
        );
    }
    assert_eq!(std::fs::read(outside).unwrap(), b"private");
}

#[test]
fn separate_mount_staging_preserves_workspace_local_atomic_create() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let workspace = tempfile::tempdir_in("/dev/shm").unwrap();
    let staging = tempfile::tempdir().unwrap();
    std::fs::set_permissions(staging.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_ne!(
        workspace.path().metadata().unwrap().dev(),
        staging.path().metadata().unwrap().dev()
    );
    let owner = Owner(ActorId::new());
    let session = SessionId::new();
    let filesystem = LocalFilesystem::new_with_staging(
        workspace.path(),
        session,
        "workspace".into(),
        true,
        staging.path(),
    )
    .unwrap()
    .with_writes(staging.path(), true)
    .unwrap();
    assert!(matches!(
        filesystem
            .execute(
                &owner,
                &request(&owner, session, "", FilesystemOperation::Capabilities)
            )
            .unwrap(),
        FilesystemResponse::Capabilities {
            is_create_supported: true,
            is_write_supported: false,
            ..
        }
    ));
    let create = request(
        &owner,
        session,
        ".gatehouse-history-test.jsonl",
        FilesystemOperation::Create {
            bytes: b"archive content".to_vec(),
        },
    );
    assert!(matches!(
        filesystem.execute(&owner, &create).unwrap(),
        FilesystemResponse::Created { .. }
    ));
    assert!(matches!(
        filesystem.execute(&owner, &create),
        Err(FilesystemError::Conflict)
    ));
    assert_eq!(
        std::fs::read(workspace.path().join(&create.path)).unwrap(),
        b"archive content"
    );
    assert_eq!(std::fs::read_dir(staging.path()).unwrap().count(), 0);
}

#[test]
fn kernel_mount_identity_uses_mount_boundaries_not_only_device_numbers() {
    let directory = tempfile::tempdir().unwrap();
    let first = crate::sys::open_root(directory.path()).unwrap();
    let second = crate::sys::open_root(directory.path()).unwrap();
    assert!(crate::mount::is_same_mount(&first, &second).unwrap());
    let other = crate::sys::open_root(std::path::Path::new("/proc")).unwrap();
    assert!(!crate::mount::is_same_mount(&first, &other).unwrap());
}

#[test]
fn same_device_container_bind_mounts_are_not_valid_private_staging_pairs() {
    use std::os::{fd::AsRawFd, unix::fs::MetadataExt};
    let (Ok(first), Ok(second)) = (
        std::fs::File::open("/etc/hosts"),
        std::fs::File::open("/etc/resolv.conf"),
    ) else {
        return;
    };
    let mount_id = |file: &std::fs::File| {
        std::fs::read_to_string(format!("/proc/self/fdinfo/{}", file.as_raw_fd()))
            .unwrap()
            .lines()
            .find_map(|line| line.strip_prefix("mnt_id:\t").map(str::to_owned))
            .unwrap()
    };
    if first.metadata().unwrap().dev() != second.metadata().unwrap().dev()
        || mount_id(&first) == mount_id(&second)
    {
        return;
    }
    // Container bind mounts commonly share a device while Linux rejects links between them.
    assert!(!crate::mount::is_same_mount(&first, &second).unwrap());
}

#[test]
fn portable_checkpoint_restores_filtered_files_and_refuses_existing_edits() {
    use mochiba_checkpoint::CaptureRules;
    use std::os::unix::fs::PermissionsExt;
    let source = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    let staging = tempfile::tempdir().unwrap();
    std::fs::set_permissions(staging.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::create_dir(source.path().join("src")).unwrap();
    std::fs::create_dir(source.path().join("empty")).unwrap();
    std::fs::create_dir(source.path().join(".gemini")).unwrap();
    std::fs::write(source.path().join(".gemini/settings.json"), "{}").unwrap();
    std::fs::write(source.path().join("src/run"), [0, 254, 255]).unwrap();
    std::fs::set_permissions(
        source.path().join("src/run"),
        std::fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    std::fs::write(source.path().join(".env"), "private").unwrap();
    std::fs::write(source.path().join(".gitignore"), "private*\n").unwrap();
    std::fs::write(source.path().join("private-local"), "private").unwrap();
    std::fs::write(source.path().join("cache.log"), "local").unwrap();
    let rules = CaptureRules {
        excludes: vec!["*.log".into()],
        honor_gitignore: true,
        max_file_bytes: 65536,
        max_snapshot_bytes: 131_072,
    };
    let access = |dir: &std::path::Path| {
        crate::LocalFilesystem::new_with_staging(
            dir,
            gatehouse_wire::SessionId::new(),
            "workspace".into(),
            true,
            staging.path(),
        )
        .unwrap()
    };
    let archived = access(source.path()).capture_checkpoint(&rules).unwrap();
    let entries = archived.unpack().unwrap();
    assert!(entries.contains_key("src/run") && entries.contains_key("empty"));
    assert!(
        !entries.contains_key(".env")
            && !entries.keys().any(|path| path.starts_with(".gemini"))
            && !entries.contains_key("private-local")
            && !entries.contains_key("cache.log")
    );
    let receiver = access(target.path());
    receiver.restore_checkpoint(&archived, &rules).unwrap();
    receiver.restore_checkpoint(&archived, &rules).unwrap();
    assert_eq!(
        std::fs::read(target.path().join("src/run")).unwrap(),
        [0, 254, 255]
    );
    assert_ne!(
        std::fs::metadata(target.path().join("src/run"))
            .unwrap()
            .permissions()
            .mode()
            & 0o100,
        0
    );
    std::fs::write(target.path().join("src/run"), "independent edit").unwrap();
    assert!(matches!(
        receiver.restore_checkpoint(&archived, &rules),
        Err(crate::FilesystemError::Conflict)
    ));
    assert_eq!(
        std::fs::read_to_string(target.path().join("src/run")).unwrap(),
        "independent edit"
    );
}

#[test]
fn staging_rejects_sticky_and_group_accessible_directories() {
    use std::os::unix::fs::PermissionsExt;
    for mode in [0o1700, 0o710, 0o701] {
        let directory = tempfile::tempdir().unwrap();
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(mode)).unwrap();
        assert!(
            matches!(
                crate::staging::PrivateStaging::new(directory.path()),
                Err(FilesystemError::Unauthorized)
            ),
            "mode {mode:o} should be rejected"
        );
    }
}

#[test]
fn private_staging_create_rejects_dangling_symlink_without_creating_target() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path().join("workspace");
    let staging = directory.path().join("control");
    let missing_target = directory.path().join("outside-target");
    std::fs::create_dir(&workspace).unwrap();
    std::fs::create_dir(&staging).unwrap();
    std::fs::set_permissions(&staging, std::fs::Permissions::from_mode(0o700)).unwrap();
    symlink(&missing_target, workspace.join("dangling")).unwrap();
    let parent = crate::sys::open_root(&workspace).unwrap();
    let private = crate::staging::PrivateStaging::new(&staging).unwrap();
    assert!(matches!(
        private.create(&parent, "dangling", b"payload", crate::FileOwner::current()),
        Err(FilesystemError::Conflict)
    ));
    assert!(!missing_target.exists());
    assert_eq!(std::fs::read_dir(&staging).unwrap().count(), 0);
}

#[test]
fn distinct_owner_handoff_gates_capabilities_and_cleans_staging_on_failure() {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path().join("workspace");
    let staging = directory.path().join("control");
    std::fs::create_dir(&workspace).unwrap();
    std::fs::create_dir(&staging).unwrap();
    std::fs::set_permissions(&staging, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(workspace.join("existing.txt"), "keep").unwrap();

    let current = crate::FileOwner::current();
    let distinct = if current.uid == 0 {
        crate::FileOwner {
            uid: 65_534,
            gid: 65_534,
        }
    } else {
        crate::FileOwner {
            uid: current.uid.saturating_add(1),
            gid: current.gid.saturating_add(1),
        }
    };
    let session = SessionId::new();
    let owner = Owner(ActorId::new());
    let fs = LocalFilesystem::new_with_staging_for_owner(
        &workspace,
        session,
        "workspace".into(),
        true,
        &staging,
        distinct,
    )
    .unwrap()
    .with_writes(&staging, true)
    .unwrap();
    // Construction probes must never leave temporary files inside staging.
    assert_eq!(std::fs::read_dir(&staging).unwrap().count(), 0);

    let FilesystemResponse::Read { bytes, version, .. } = fs
        .execute(
            &owner,
            &request(
                &owner,
                session,
                "existing.txt",
                FilesystemOperation::Read {
                    offset: 0,
                    length: 32,
                },
            ),
        )
        .unwrap()
    else {
        panic!("read");
    };
    assert_eq!(bytes, b"keep");

    let FilesystemResponse::Capabilities {
        is_read_supported,
        is_create_supported,
        is_write_supported,
        ..
    } = fs
        .execute(
            &owner,
            &request(&owner, session, "", FilesystemOperation::Capabilities),
        )
        .unwrap()
    else {
        panic!("capabilities");
    };
    assert!(is_read_supported);

    if current.uid == 0 {
        assert!(is_create_supported && is_write_supported);
        assert_privileged_distinct_handoff(
            &fs, &owner, session, &workspace, current, distinct, version,
        );
    } else {
        assert!(!is_create_supported && !is_write_supported);
        assert_unprivileged_distinct_refusal(
            &fs, &owner, session, &workspace, &staging, distinct, version,
        );
    }
    assert_eq!(std::fs::read_dir(&staging).unwrap().count(), 0);
}

fn assert_privileged_distinct_handoff(
    fs: &LocalFilesystem,
    owner: &Owner,
    session: SessionId,
    workspace: &std::path::Path,
    current: crate::FileOwner,
    distinct: crate::FileOwner,
    existing_version: String,
) {
    use std::os::unix::fs::MetadataExt;
    fs.execute(
        owner,
        &request(
            owner,
            session,
            "uploaded.txt",
            FilesystemOperation::Create {
                bytes: b"owned".to_vec(),
            },
        ),
    )
    .unwrap();
    let uploaded = std::fs::metadata(workspace.join("uploaded.txt")).unwrap();
    assert_eq!(
        (uploaded.uid(), uploaded.gid()),
        (distinct.uid, distinct.gid)
    );
    assert_eq!(uploaded.mode() & 0o777, 0o600);
    // Existing workspace entries must retain their original ownership.
    let existing = std::fs::metadata(workspace.join("existing.txt")).unwrap();
    assert_eq!((existing.uid(), existing.gid()), (current.uid, current.gid));
    let root_meta = std::fs::metadata(workspace).unwrap();
    assert_eq!(
        (root_meta.uid(), root_meta.gid()),
        (current.uid, current.gid)
    );

    let FilesystemResponse::Read {
        version: uploaded_version,
        ..
    } = fs
        .execute(
            owner,
            &request(
                owner,
                session,
                "uploaded.txt",
                FilesystemOperation::Read {
                    offset: 0,
                    length: 32,
                },
            ),
        )
        .unwrap()
    else {
        panic!("read uploaded");
    };
    fs.execute(
        owner,
        &request(
            owner,
            session,
            "uploaded.txt",
            FilesystemOperation::Write {
                bytes: b"updated".to_vec(),
                expected_version: uploaded_version,
            },
        ),
    )
    .unwrap();
    let updated = std::fs::metadata(workspace.join("uploaded.txt")).unwrap();
    assert_eq!((updated.uid(), updated.gid()), (distinct.uid, distinct.gid));
    // Daemon-owned files in the workspace are not owned by the distinct session UID.
    assert!(matches!(
        fs.execute(
            owner,
            &request(
                owner,
                session,
                "existing.txt",
                FilesystemOperation::Write {
                    bytes: b"overwrite".to_vec(),
                    expected_version: existing_version,
                },
            ),
        ),
        Err(FilesystemError::Unsupported)
    ));
}

fn assert_unprivileged_distinct_refusal(
    fs: &LocalFilesystem,
    owner: &Owner,
    session: SessionId,
    workspace: &std::path::Path,
    staging: &std::path::Path,
    distinct: crate::FileOwner,
    existing_version: String,
) {
    assert!(matches!(
        fs.execute(
            owner,
            &request(
                owner,
                session,
                "uploaded.txt",
                FilesystemOperation::Create {
                    bytes: b"blocked".to_vec(),
                },
            ),
        ),
        Err(FilesystemError::Unsupported)
    ));
    assert!(!workspace.join("uploaded.txt").exists());
    assert!(matches!(
        fs.execute(
            owner,
            &request(
                owner,
                session,
                "existing.txt",
                FilesystemOperation::Write {
                    bytes: b"blocked".to_vec(),
                    expected_version: existing_version,
                },
            ),
        ),
        Err(FilesystemError::Unsupported)
    ));
    // Direct staging attempts fail cleanly at fchown without leaking temp files.
    let parent = crate::sys::open_root(workspace).unwrap();
    let private = crate::staging::PrivateStaging::new(staging).unwrap();
    assert!(matches!(
        private.create(&parent, "leaked.txt", b"blocked", distinct),
        Err(FilesystemError::Unsupported)
    ));
    assert!(matches!(
        private.replace(&parent, "existing.txt", b"blocked", 0o600, distinct, || Ok(
            ()
        )),
        Err(FilesystemError::Unsupported)
    ));
    assert!(!workspace.join("leaked.txt").exists());
    assert_eq!(
        std::fs::read_to_string(workspace.join("existing.txt")).unwrap(),
        "keep"
    );
}

#[test]
fn mkdir_rename_and_delete_round_trip_with_version_checks() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace");
    let staging = dir.path().join("control");
    std::fs::create_dir(&workspace).unwrap();
    std::fs::create_dir(&staging).unwrap();
    std::fs::set_permissions(&staging, std::fs::Permissions::from_mode(0o700)).unwrap();
    let session = SessionId::new();
    let owner = Owner(ActorId::new());
    let fs =
        LocalFilesystem::new_with_staging(&workspace, session, "workspace".into(), true, &staging)
            .unwrap()
            .with_writes(&staging, true)
            .unwrap()
            .with_deletes(true)
            .unwrap();

    assert_full_capabilities(&fs, &owner, session);
    let created = assert_mkdir_and_create(&fs, &owner, session);
    let renamed = assert_rename_checks(&fs, &owner, session, &workspace, created.version);
    assert_delete_checks(&fs, &owner, session, &workspace, renamed.version);
    assert_eq!(std::fs::read_dir(&staging).unwrap().count(), 0);
}

fn assert_full_capabilities(fs: &LocalFilesystem, owner: &Owner, session: SessionId) {
    let FilesystemResponse::Capabilities {
        is_read_supported,
        is_create_supported,
        is_write_supported,
        is_mkdir_supported,
        is_rename_supported,
        is_delete_supported,
        is_session_stopped,
        ..
    } = fs
        .execute(
            owner,
            &request(owner, session, "", FilesystemOperation::Capabilities),
        )
        .unwrap()
    else {
        panic!("capabilities");
    };
    assert!(
        is_read_supported
            && is_create_supported
            && is_write_supported
            && is_mkdir_supported
            && is_rename_supported
            && is_delete_supported
            && !is_session_stopped
    );
}

fn assert_mkdir_and_create(
    fs: &LocalFilesystem,
    owner: &Owner,
    session: SessionId,
) -> gatehouse_wire::FilesystemEntry {
    let FilesystemResponse::DirectoryCreated { entry: folder } = fs
        .execute(
            owner,
            &request(owner, session, "sub", FilesystemOperation::Mkdir),
        )
        .unwrap()
    else {
        panic!("mkdir");
    };
    assert!(folder.is_directory);
    assert_eq!(folder.name, "sub");
    assert!(matches!(
        fs.execute(
            owner,
            &request(owner, session, "sub", FilesystemOperation::Mkdir)
        ),
        Err(FilesystemError::Conflict)
    ));
    let FilesystemResponse::Created { entry: created } = fs
        .execute(
            owner,
            &request(
                owner,
                session,
                "sub/a.txt",
                FilesystemOperation::Create {
                    bytes: b"v1".to_vec(),
                },
            ),
        )
        .unwrap()
    else {
        panic!("create");
    };
    fs.execute(
        owner,
        &request(
            owner,
            session,
            "sub/existing.txt",
            FilesystemOperation::Create {
                bytes: b"keep".to_vec(),
            },
        ),
    )
    .unwrap();
    created
}

fn assert_rename_checks(
    fs: &LocalFilesystem,
    owner: &Owner,
    session: SessionId,
    workspace: &std::path::Path,
    version: String,
) -> gatehouse_wire::FilesystemEntry {
    assert!(matches!(
        fs.execute(
            owner,
            &request(
                owner,
                session,
                "sub/a.txt",
                FilesystemOperation::Rename {
                    destination: "sub/b.txt".into(),
                    expected_version: "stale-version".into(),
                },
            ),
        ),
        Err(FilesystemError::Conflict)
    ));
    assert!(matches!(
        fs.execute(
            owner,
            &request(
                owner,
                session,
                "sub/a.txt",
                FilesystemOperation::Rename {
                    destination: "sub/existing.txt".into(),
                    expected_version: version.clone(),
                },
            ),
        ),
        Err(FilesystemError::Conflict)
    ));
    assert_eq!(
        std::fs::read_to_string(workspace.join("sub/existing.txt")).unwrap(),
        "keep"
    );
    let FilesystemResponse::Renamed { entry: renamed } = fs
        .execute(
            owner,
            &request(
                owner,
                session,
                "sub/a.txt",
                FilesystemOperation::Rename {
                    destination: "sub/b.txt".into(),
                    expected_version: version,
                },
            ),
        )
        .unwrap()
    else {
        panic!("rename");
    };
    assert_eq!(renamed.name, "b.txt");
    assert!(!workspace.join("sub/a.txt").exists());
    assert_eq!(
        std::fs::read_to_string(workspace.join("sub/b.txt")).unwrap(),
        "v1"
    );
    renamed
}

fn assert_delete_checks(
    fs: &LocalFilesystem,
    owner: &Owner,
    session: SessionId,
    workspace: &std::path::Path,
    renamed_version: String,
) {
    let FilesystemResponse::Stat { entry: dir_stat } = fs
        .execute(
            owner,
            &request(owner, session, "sub", FilesystemOperation::Stat),
        )
        .unwrap()
    else {
        panic!("stat");
    };
    assert!(matches!(
        fs.execute(
            owner,
            &request(
                owner,
                session,
                "sub",
                FilesystemOperation::Delete {
                    expected_version: dir_stat.version,
                },
            ),
        ),
        Err(FilesystemError::Conflict)
    ));
    assert!(matches!(
        fs.execute(
            owner,
            &request(
                owner,
                session,
                "sub/b.txt",
                FilesystemOperation::Delete {
                    expected_version: "stale".into(),
                },
            ),
        ),
        Err(FilesystemError::Conflict)
    ));
    for (path, version) in [
        ("sub/b.txt", Some(renamed_version)),
        ("sub/existing.txt", None),
        ("sub", None),
    ] {
        let expected_version = version.unwrap_or_else(|| {
            let FilesystemResponse::Stat { entry } = fs
                .execute(
                    owner,
                    &request(owner, session, path, FilesystemOperation::Stat),
                )
                .unwrap()
            else {
                panic!("stat {path}");
            };
            entry.version
        });
        assert!(matches!(
            fs.execute(
                owner,
                &request(
                    owner,
                    session,
                    path,
                    FilesystemOperation::Delete { expected_version },
                ),
            ),
            Ok(FilesystemResponse::Deleted)
        ));
    }
    assert!(!workspace.join("sub").exists());
}

#[test]
#[allow(clippy::too_many_lines)]
fn mutations_reject_symlinks_hardlinks_traversal_and_protected_names() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace");
    let staging = dir.path().join("control");
    let outside = dir.path().join("outside");
    std::fs::create_dir(&workspace).unwrap();
    std::fs::create_dir(&staging).unwrap();
    std::fs::create_dir(&outside).unwrap();
    std::fs::set_permissions(&staging, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(outside.join("secret.txt"), "secret").unwrap();
    std::fs::write(workspace.join("plain.txt"), "plain").unwrap();
    std::fs::write(workspace.join(".env"), "TOKEN=x").unwrap();
    std::fs::create_dir(workspace.join("dir")).unwrap();
    symlink(&outside, workspace.join("escape")).unwrap();
    std::fs::hard_link(outside.join("secret.txt"), workspace.join("hardlink.txt")).unwrap();

    let session = SessionId::new();
    let owner = Owner(ActorId::new());
    let fs =
        LocalFilesystem::new_with_staging(&workspace, session, "workspace".into(), true, &staging)
            .unwrap()
            .with_writes(&staging, true)
            .unwrap()
            .with_deletes(true)
            .unwrap();

    let FilesystemResponse::Stat { entry: plain } = fs
        .execute(
            &owner,
            &request(&owner, session, "plain.txt", FilesystemOperation::Stat),
        )
        .unwrap()
    else {
        panic!("stat");
    };

    // Traversal, symlink, and protected names are rejected for mkdir.
    for bad in [
        "../escape",
        "escape/newdir",
        ".env",
        ".git",
        ".control",
        "dir/.env",
    ] {
        assert!(
            fs.execute(
                &owner,
                &request(&owner, session, bad, FilesystemOperation::Mkdir)
            )
            .is_err(),
            "mkdir should reject {bad}"
        );
    }
    assert!(!outside.join("newdir").exists());

    // Rename rejects protected destinations, symlinks, traversal, hardlinks, and ancestor nesting.
    for dest in ["../moved", "escape/moved", ".env", ".git", "dir/.control"] {
        assert!(
            fs.execute(
                &owner,
                &request(
                    &owner,
                    session,
                    "plain.txt",
                    FilesystemOperation::Rename {
                        destination: dest.into(),
                        expected_version: plain.version.clone(),
                    },
                ),
            )
            .is_err(),
            "rename should reject destination {dest}"
        );
    }
    assert!(
        fs.execute(
            &owner,
            &request(
                &owner,
                session,
                "dir",
                FilesystemOperation::Rename {
                    destination: "dir/child".into(),
                    expected_version: "v".into(),
                },
            ),
        )
        .is_err()
    );
    for bad_src in [".env", "escape", "escape/secret.txt", "hardlink.txt"] {
        assert!(
            fs.execute(
                &owner,
                &request(
                    &owner,
                    session,
                    bad_src,
                    FilesystemOperation::Delete {
                        expected_version: plain.version.clone(),
                    },
                ),
            )
            .is_err(),
            "delete should reject {bad_src}"
        );
    }
    assert!(outside.join("secret.txt").exists());
    assert!(workspace.join(".env").exists());
    assert!(workspace.join("hardlink.txt").exists());
}

#[test]
fn distinct_uid_gating_for_mkdir_rename_and_delete() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace");
    let staging = dir.path().join("control");
    std::fs::create_dir(&workspace).unwrap();
    std::fs::create_dir(&staging).unwrap();
    std::fs::set_permissions(&staging, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(workspace.join("daemon.txt"), "daemon").unwrap();

    let current = crate::FileOwner::current();
    let distinct = if current.uid == 0 {
        crate::FileOwner {
            uid: 65_534,
            gid: 65_534,
        }
    } else {
        crate::FileOwner {
            uid: current.uid.saturating_add(1),
            gid: current.gid.saturating_add(1),
        }
    };
    let session = SessionId::new();
    let owner = Owner(ActorId::new());
    let fs = LocalFilesystem::new_with_staging_for_owner(
        &workspace,
        session,
        "workspace".into(),
        true,
        &staging,
        distinct,
    )
    .unwrap()
    .with_writes(&staging, true)
    .unwrap()
    .with_deletes_with_staging(&staging, true)
    .unwrap();

    let FilesystemResponse::Stat {
        entry: daemon_entry,
    } = fs
        .execute(
            &owner,
            &request(&owner, session, "daemon.txt", FilesystemOperation::Stat),
        )
        .unwrap()
    else {
        panic!("stat");
    };
    if current.uid == 0 {
        assert_privileged_distinct_mutations(
            &fs,
            &owner,
            session,
            &workspace,
            distinct,
            daemon_entry.version,
        );
    } else {
        assert_unprivileged_distinct_mutations(
            &fs,
            &owner,
            session,
            &workspace,
            daemon_entry.version,
        );
    }
    assert_eq!(std::fs::read_dir(&staging).unwrap().count(), 0);
}

fn assert_privileged_distinct_mutations(
    fs: &LocalFilesystem,
    owner: &Owner,
    session: SessionId,
    workspace: &std::path::Path,
    distinct: crate::FileOwner,
    daemon_version: String,
) {
    use std::os::unix::fs::MetadataExt;
    let FilesystemResponse::DirectoryCreated { entry: created_dir } = fs
        .execute(
            owner,
            &request(owner, session, "owned-dir", FilesystemOperation::Mkdir),
        )
        .unwrap()
    else {
        panic!("mkdir");
    };
    let meta = std::fs::metadata(workspace.join("owned-dir")).unwrap();
    assert_eq!((meta.uid(), meta.gid()), (distinct.uid, distinct.gid));
    assert!(matches!(
        fs.execute(
            owner,
            &request(
                owner,
                session,
                "daemon.txt",
                FilesystemOperation::Delete {
                    expected_version: daemon_version,
                },
            ),
        ),
        Err(FilesystemError::Unsupported)
    ));
    let FilesystemResponse::Renamed { entry: moved } = fs
        .execute(
            owner,
            &request(
                owner,
                session,
                "owned-dir",
                FilesystemOperation::Rename {
                    destination: "renamed-dir".into(),
                    expected_version: created_dir.version,
                },
            ),
        )
        .unwrap()
    else {
        panic!("rename");
    };
    assert!(matches!(
        fs.execute(
            owner,
            &request(
                owner,
                session,
                "renamed-dir",
                FilesystemOperation::Delete {
                    expected_version: moved.version,
                },
            ),
        ),
        Ok(FilesystemResponse::Deleted)
    ));
}

fn assert_unprivileged_distinct_mutations(
    fs: &LocalFilesystem,
    owner: &Owner,
    session: SessionId,
    workspace: &std::path::Path,
    daemon_version: String,
) {
    let FilesystemResponse::Capabilities {
        is_read_supported,
        is_create_supported,
        is_write_supported,
        is_mkdir_supported,
        is_rename_supported,
        is_delete_supported,
        ..
    } = fs
        .execute(
            owner,
            &request(owner, session, "", FilesystemOperation::Capabilities),
        )
        .unwrap()
    else {
        panic!("capabilities");
    };
    assert!(
        is_read_supported
            && !is_create_supported
            && !is_write_supported
            && !is_mkdir_supported
            && !is_rename_supported
            && !is_delete_supported
    );
    assert!(matches!(
        fs.execute(
            owner,
            &request(owner, session, "blocked-dir", FilesystemOperation::Mkdir),
        ),
        Err(FilesystemError::Unsupported)
    ));
    assert!(matches!(
        fs.execute(
            owner,
            &request(
                owner,
                session,
                "daemon.txt",
                FilesystemOperation::Rename {
                    destination: "moved.txt".into(),
                    expected_version: daemon_version.clone(),
                },
            ),
        ),
        Err(FilesystemError::Unsupported)
    ));
    assert!(matches!(
        fs.execute(
            owner,
            &request(
                owner,
                session,
                "daemon.txt",
                FilesystemOperation::Delete {
                    expected_version: daemon_version,
                },
            ),
        ),
        Err(FilesystemError::Unsupported)
    ));
    assert!(!workspace.join("blocked-dir").exists());
}

#[test]
fn stopped_read_only_mode_allows_reads_refuses_mutations_and_detects_unlinked_root() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    std::fs::write(workspace.join("note.txt"), "retained").unwrap();
    let session = SessionId::new();
    let owner = Owner(ActorId::new());
    let live = LocalFilesystem::new(&workspace, session, "workspace".into(), true)
        .unwrap()
        .with_renames(true)
        .unwrap()
        .with_deletes(true)
        .unwrap();
    let stopped = live.as_stopped_read_only().unwrap();

    let FilesystemResponse::Capabilities {
        is_read_supported,
        is_create_supported,
        is_write_supported,
        is_mkdir_supported,
        is_rename_supported,
        is_delete_supported,
        is_session_stopped,
        ..
    } = stopped
        .execute(
            &owner,
            &request(&owner, session, "", FilesystemOperation::Capabilities),
        )
        .unwrap()
    else {
        panic!("capabilities");
    };
    assert!(is_read_supported);
    assert!(is_session_stopped);
    assert!(!is_create_supported);
    assert!(!is_write_supported);
    assert!(!is_mkdir_supported);
    assert!(!is_rename_supported);
    assert!(!is_delete_supported);

    let FilesystemResponse::Read { bytes, version, .. } = stopped
        .execute(
            &owner,
            &request(
                &owner,
                session,
                "note.txt",
                FilesystemOperation::Read {
                    offset: 0,
                    length: 64,
                },
            ),
        )
        .unwrap()
    else {
        panic!("read");
    };
    assert_eq!(bytes, b"retained");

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
            stopped.execute(&owner, &request(&owner, session, "note.txt", op)),
            Err(FilesystemError::Unsupported)
        ));
    }

    std::fs::remove_dir_all(&workspace).unwrap();
    assert!(!stopped.is_root_linked());
    assert!(matches!(
        stopped.execute(
            &owner,
            &request(&owner, session, "", FilesystemOperation::Capabilities)
        ),
        Err(FilesystemError::Unavailable)
    ));
}
