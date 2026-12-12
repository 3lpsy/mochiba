use base64::{Engine as _, engine::general_purpose::STANDARD};
use gatehouse_wire::{
    ActorId, FilesystemOperation, FilesystemRequest, FilesystemResponse, RequestId, SessionId,
};
use sha2::{Digest, Sha256};
use std::os::unix::fs::PermissionsExt;

use crate::{FilesystemAuthorizer, FilesystemError, LocalFilesystem};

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

fn req(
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

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn setup_dirs() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace");
    let staging = dir.path().join(".control");
    std::fs::create_dir(&workspace).unwrap();
    std::fs::create_dir(&staging).unwrap();
    std::fs::set_permissions(&staging, std::fs::Permissions::from_mode(0o700)).unwrap();
    (dir, workspace, staging)
}

#[allow(clippy::too_many_lines)]
#[test]
fn create_only_local_session_attaches_staging_for_chunked_upload_and_attachment_staging() {
    let (_dir, workspace, staging) = setup_dirs();
    let session = SessionId::new();
    let owner = Owner(ActorId::new());
    // CreateFiles enabled WITHOUT WriteFiles on standard current-owner Linux session.
    let fs =
        LocalFilesystem::new_with_staging(&workspace, session, "workspace".into(), true, &staging)
            .unwrap();

    let FilesystemResponse::Capabilities {
        is_create_supported,
        is_write_supported,
        is_chunked_upload_supported,
        max_upload_bytes,
        is_attachment_staging_supported,
        ..
    } = fs
        .execute(
            &owner,
            &req(&owner, session, "", FilesystemOperation::Capabilities),
        )
        .unwrap()
    else {
        panic!("expected capabilities");
    };
    assert!(is_create_supported);
    assert!(!is_write_supported);
    assert!(is_chunked_upload_supported);
    assert_eq!(max_upload_bytes, gatehouse_wire::MAX_WORKSPACE_UPLOAD_BYTES);
    assert!(is_attachment_staging_supported);

    // Chunked create works with CreateFiles only.
    let data = vec![b'x'; 300_000];
    let digest = sha256_hex(&data);
    let upload_id = RequestId::new();
    fs.execute(
        &owner,
        &req(
            &owner,
            session,
            "large.bin",
            FilesystemOperation::BeginUpload {
                upload_id,
                total_size: data.len() as u64,
                expected_sha256: digest.clone(),
                expected_version: None,
            },
        ),
    )
    .unwrap();
    for (idx, part) in data.chunks(200_000).enumerate() {
        fs.execute(
            &owner,
            &req(
                &owner,
                session,
                "large.bin",
                FilesystemOperation::WriteChunk {
                    upload_id,
                    offset: (idx * 200_000) as u64,
                    is_overwrite: false,
                    data_base64: STANDARD.encode(part),
                },
            ),
        )
        .unwrap();
    }
    // Overwrite flag mismatch against staged create must fail with Unauthorized.
    assert!(matches!(
        fs.execute(
            &owner,
            &req(
                &owner,
                session,
                "large.bin",
                FilesystemOperation::CommitUpload {
                    upload_id,
                    is_overwrite: true,
                    expected_sha256: digest.clone(),
                },
            ),
        ),
        Err(FilesystemError::Unauthorized)
    ));
    let FilesystemResponse::UploadCommitted { entry, sha256 } = fs
        .execute(
            &owner,
            &req(
                &owner,
                session,
                "large.bin",
                FilesystemOperation::CommitUpload {
                    upload_id,
                    is_overwrite: false,
                    expected_sha256: digest.clone(),
                },
            ),
        )
        .unwrap()
    else {
        panic!("expected UploadCommitted");
    };
    assert_eq!(sha256, digest);
    assert_eq!(entry.size, data.len() as u64);
    assert_eq!(std::fs::read(workspace.join("large.bin")).unwrap(), data);

    // Overwrite begin must fail when WriteFiles is disabled.
    assert!(matches!(
        fs.execute(
            &owner,
            &req(
                &owner,
                session,
                "large.bin",
                FilesystemOperation::BeginUpload {
                    upload_id: RequestId::new(),
                    total_size: 4,
                    expected_sha256: sha256_hex(b"test"),
                    expected_version: Some(entry.version),
                },
            ),
        ),
        Err(FilesystemError::Unsupported)
    ));
}

#[allow(clippy::too_many_lines)]
#[test]
fn chunked_overwrite_version_check_sha_mismatch_abort_and_read_chunk_work() {
    let (_dir, workspace, staging) = setup_dirs();
    std::fs::write(workspace.join("target.bin"), b"initial").unwrap();
    let session = SessionId::new();
    let owner = Owner(ActorId::new());
    let fs =
        LocalFilesystem::new_with_staging(&workspace, session, "workspace".into(), true, &staging)
            .unwrap()
            .with_writes(&staging, true)
            .unwrap();

    let FilesystemResponse::Stat { entry } = fs
        .execute(
            &owner,
            &req(&owner, session, "target.bin", FilesystemOperation::Stat),
        )
        .unwrap()
    else {
        panic!("stat");
    };

    // Exclusive create on existing file returns Conflict (RENAME_NOREPLACE).
    let dup_id = RequestId::new();
    let payload = b"replacement-body";
    let digest = sha256_hex(payload);
    fs.execute(
        &owner,
        &req(
            &owner,
            session,
            "target.bin",
            FilesystemOperation::BeginUpload {
                upload_id: dup_id,
                total_size: payload.len() as u64,
                expected_sha256: digest.clone(),
                expected_version: None,
            },
        ),
    )
    .unwrap();
    fs.execute(
        &owner,
        &req(
            &owner,
            session,
            "target.bin",
            FilesystemOperation::WriteChunk {
                upload_id: dup_id,
                offset: 0,
                is_overwrite: false,
                data_base64: STANDARD.encode(payload),
            },
        ),
    )
    .unwrap();
    assert!(matches!(
        fs.execute(
            &owner,
            &req(
                &owner,
                session,
                "target.bin",
                FilesystemOperation::CommitUpload {
                    upload_id: dup_id,
                    is_overwrite: false,
                    expected_sha256: digest.clone(),
                },
            ),
        ),
        Err(FilesystemError::Conflict)
    ));

    // Version-matched overwrite succeeds.
    let ov_id = RequestId::new();
    fs.execute(
        &owner,
        &req(
            &owner,
            session,
            "target.bin",
            FilesystemOperation::BeginUpload {
                upload_id: ov_id,
                total_size: payload.len() as u64,
                expected_sha256: digest.clone(),
                expected_version: Some(entry.version.clone()),
            },
        ),
    )
    .unwrap();
    fs.execute(
        &owner,
        &req(
            &owner,
            session,
            "target.bin",
            FilesystemOperation::WriteChunk {
                upload_id: ov_id,
                offset: 0,
                is_overwrite: true,
                data_base64: STANDARD.encode(payload),
            },
        ),
    )
    .unwrap();
    fs.execute(
        &owner,
        &req(
            &owner,
            session,
            "target.bin",
            FilesystemOperation::CommitUpload {
                upload_id: ov_id,
                is_overwrite: true,
                expected_sha256: digest.clone(),
            },
        ),
    )
    .unwrap();
    assert_eq!(
        std::fs::read(workspace.join("target.bin")).unwrap(),
        payload
    );

    // SHA-256 mismatch rejects and unlinks temp file cleanly.
    let bad_id = RequestId::new();
    fs.execute(
        &owner,
        &req(
            &owner,
            session,
            "corrupt.bin",
            FilesystemOperation::BeginUpload {
                upload_id: bad_id,
                total_size: 4,
                expected_sha256: sha256_hex(b"good"),
                expected_version: None,
            },
        ),
    )
    .unwrap();
    fs.execute(
        &owner,
        &req(
            &owner,
            session,
            "corrupt.bin",
            FilesystemOperation::WriteChunk {
                upload_id: bad_id,
                offset: 0,
                is_overwrite: false,
                data_base64: STANDARD.encode(b"evil"),
            },
        ),
    )
    .unwrap();
    assert!(matches!(
        fs.execute(
            &owner,
            &req(
                &owner,
                session,
                "corrupt.bin",
                FilesystemOperation::CommitUpload {
                    upload_id: bad_id,
                    is_overwrite: false,
                    expected_sha256: sha256_hex(b"good"),
                },
            ),
        ),
        Err(FilesystemError::Conflict)
    ));

    // AbortUpload removes staged temp file immediately.
    let abort_id = RequestId::new();
    fs.execute(
        &owner,
        &req(
            &owner,
            session,
            "aborted.bin",
            FilesystemOperation::BeginUpload {
                upload_id: abort_id,
                total_size: 4,
                expected_sha256: sha256_hex(b"1234"),
                expected_version: None,
            },
        ),
    )
    .unwrap();
    fs.execute(
        &owner,
        &req(
            &owner,
            session,
            "aborted.bin",
            FilesystemOperation::AbortUpload {
                upload_id: abort_id,
                is_overwrite: false,
            },
        ),
    )
    .unwrap();
    assert_eq!(std::fs::read_dir(&staging).unwrap().count(), 0);

    // ReadChunk works on both live and stopped read-only handles.
    let stopped = fs.as_stopped_read_only().unwrap();
    let FilesystemResponse::ReadChunk {
        data_base64,
        total_size,
        is_eof,
        ..
    } = stopped
        .execute(
            &owner,
            &req(
                &owner,
                session,
                "target.bin",
                FilesystemOperation::ReadChunk {
                    offset: 0,
                    length: 1024,
                },
            ),
        )
        .unwrap()
    else {
        panic!("expected ReadChunk");
    };
    assert!(is_eof);
    assert_eq!(total_size, payload.len() as u64);
    assert_eq!(STANDARD.decode(data_base64).unwrap(), payload);
}

#[test]
fn stage_attachment_is_idempotent_on_matching_sha_and_rejects_mismatch_or_symlink() {
    let (_dir, workspace, staging) = setup_dirs();
    let session = SessionId::new();
    let fs =
        LocalFilesystem::new_with_staging(&workspace, session, "workspace".into(), true, &staging)
            .unwrap();

    let payload = b"%PDF-1.7\nhello attachment\n";
    let digest = sha256_hex(payload);
    let target = ".mochiba-attachments/1234abcd-report.pdf";

    let mut h1 = fs
        .begin_attachment_stage(target, payload.len() as u64, &digest)
        .unwrap();
    h1.write_chunk(payload).unwrap();
    let FilesystemResponse::AttachmentStaged { path, sha256, .. } =
        fs.commit_attachment_stage(h1).unwrap()
    else {
        panic!("expected AttachmentStaged");
    };
    assert_eq!(path, target);
    assert_eq!(sha256, digest);

    // Retrying with identical content succeeds idempotently and cleans up temp file.
    let mut h2 = fs
        .begin_attachment_stage(target, payload.len() as u64, &digest)
        .unwrap();
    h2.write_chunk(payload).unwrap();
    let FilesystemResponse::AttachmentStaged { sha256: s2, .. } =
        fs.commit_attachment_stage(h2).unwrap()
    else {
        panic!("expected idempotent AttachmentStaged");
    };
    assert_eq!(s2, digest);
    assert_eq!(std::fs::read_dir(&staging).unwrap().count(), 0);

    // Retrying same path with DIFFERENT content returns Conflict.
    let other = b"%PDF-1.7\ndifferent bytes!!\n";
    let mut h3 = fs
        .begin_attachment_stage(target, other.len() as u64, &sha256_hex(other))
        .unwrap();
    h3.write_chunk(other).unwrap();
    assert!(matches!(
        fs.commit_attachment_stage(h3),
        Err(FilesystemError::Conflict)
    ));
    assert_eq!(std::fs::read_dir(&staging).unwrap().count(), 0);

    // Symlinked .mochiba-attachments directory fails closed.
    let (d2, ws2, st2) = setup_dirs();
    let outside = d2.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, ws2.join(".mochiba-attachments")).unwrap();
    let fs2 =
        LocalFilesystem::new_with_staging(&ws2, session, "workspace".into(), true, &st2).unwrap();
    let mut h4 = fs2
        .begin_attachment_stage(target, payload.len() as u64, &digest)
        .unwrap();
    h4.write_chunk(payload).unwrap();
    assert!(fs2.commit_attachment_stage(h4).is_err());
}
