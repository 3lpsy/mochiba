use std::collections::VecDeque;
use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use gatehouse_webui_api::FilesystemFailure;
use gatehouse_wire::{FilesystemEntry, FilesystemOperation, FilesystemResponse, SessionId};
use mochiba_webui_component_media::MediaKind;

use super::read::{MAX_EDITABLE_TEXT_BYTES, SINGLE_SHOT_MAX_BYTES, open_workspace_file_with};
use super::request::FsError;

fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = pin!(future);
    let waker = Waker::noop();
    let mut cx = Context::from_waker(waker);
    match future.as_mut().poll(&mut cx) {
        Poll::Ready(out) => out,
        Poll::Pending => panic!("sync mock future unexpectedly returned Pending"),
    }
}

fn entry(name: &str, size: u64, version: &str) -> FilesystemEntry {
    FilesystemEntry {
        name: name.into(),
        is_directory: false,
        size,
        version: version.into(),
    }
}

#[test]
fn fs_error_maps_conflict_and_variants() {
    let conflict = FsError::from_failure(FilesystemFailure::Conflict);
    assert!(conflict.is_conflict());
    assert!(conflict.to_string().contains("changed"));

    assert_eq!(
        FsError::from_failure(FilesystemFailure::Unsupported),
        FsError::Unsupported
    );
    assert_eq!(
        FsError::from_failure(FilesystemFailure::Denied),
        FsError::Denied
    );
    assert_eq!(
        FsError::from_failure(FilesystemFailure::TooLarge),
        FsError::TooLarge
    );
    assert!(!FsError::Denied.is_conflict());
}

#[test]
fn single_shot_read_opens_small_utf8_text() {
    let session = SessionId::new();
    let mut ops = Vec::new();
    let doc = block_on(open_workspace_file_with(
        session,
        "src/lib.rs".into(),
        None,
        true,
        |_path, op| {
            ops.push(op);
            async {
                Ok(FilesystemResponse::Read {
                    bytes: b"pub fn hi() {}\n".to_vec(),
                    version: "v1".into(),
                    is_eof: true,
                })
            }
        },
    ))
    .expect("small text file opens");

    assert_eq!(ops.len(), 1);
    assert!(matches!(
        ops[0],
        FilesystemOperation::Read { offset: 0, .. }
    ));
    assert!(doc.file.is_text);
    assert!(doc.file.is_complete);
    assert_eq!(doc.file.text, "pub fn hi() {}\n");
    assert_eq!(doc.file.version, "v1");
    assert_eq!(doc.file.media_kind, MediaKind::Code);
}

#[test]
fn chunked_read_assembles_large_text_up_to_one_mib() {
    let session = SessionId::new();
    let part1 = "a".repeat(70_000);
    let part2 = "b".repeat(50_000);
    let total = (part1.len() + part2.len()) as u64;
    let mut responses = VecDeque::from([
        Ok(FilesystemResponse::Read {
            bytes: part1.as_bytes()[..65_536].to_vec(),
            version: "v2".into(),
            is_eof: false,
        }),
        Ok(FilesystemResponse::Stat {
            entry: entry("src/big.rs", total, "v2"),
        }),
        Ok(FilesystemResponse::ReadChunk {
            data_base64: STANDARD.encode(part1.as_bytes()),
            version: "v2".into(),
            total_size: total,
            is_eof: false,
        }),
        Ok(FilesystemResponse::ReadChunk {
            data_base64: STANDARD.encode(part2.as_bytes()),
            version: "v2".into(),
            total_size: total,
            is_eof: true,
        }),
    ]);

    let doc = block_on(open_workspace_file_with(
        session,
        "src/big.rs".into(),
        None,
        true,
        |_path, _op| {
            let next = responses.pop_front().expect("queued response");
            async move { next }
        },
    ))
    .expect("chunked text file opens");

    assert!(doc.file.is_text);
    assert!(doc.file.is_complete);
    assert_eq!(doc.file.size, total);
    assert_eq!(doc.file.text.len() as u64, total);
    assert_eq!(doc.file.version, "v2");
}

#[test]
fn chunked_read_rejects_mid_load_version_mismatch() {
    let session = SessionId::new();
    let total = SINGLE_SHOT_MAX_BYTES + 10_000;
    let mut responses = VecDeque::from([
        Ok(FilesystemResponse::ReadChunk {
            data_base64: STANDARD.encode(b"part1"),
            version: "v1".into(),
            total_size: total,
            is_eof: false,
        }),
        Ok(FilesystemResponse::ReadChunk {
            data_base64: STANDARD.encode(b"part2"),
            version: "v2".into(),
            total_size: total,
            is_eof: true,
        }),
    ]);

    let err = block_on(open_workspace_file_with(
        session,
        "src/race.rs".into(),
        Some(total),
        true,
        |_path, _op| {
            let next = responses.pop_front().expect("queued response");
            async move { next }
        },
    ))
    .err()
    .expect("version mismatch must fail");

    assert!(err.contains("changed while loading"));
}

#[test]
fn binary_media_and_over_one_mib_fallback_to_stat() {
    let session = SessionId::new();
    let mut image_ops = Vec::new();
    let image = block_on(open_workspace_file_with(
        session,
        "assets/logo.png".into(),
        None,
        true,
        |_path, op| {
            image_ops.push(op);
            async {
                Ok(FilesystemResponse::Stat {
                    entry: entry("assets/logo.png", 4096, "img-v1"),
                })
            }
        },
    ))
    .expect("image opens via stat");
    assert_eq!(image_ops, vec![FilesystemOperation::Stat]);
    assert!(!image.file.is_text);
    assert_eq!(image.file.media_kind, MediaKind::Image);

    let oversize = MAX_EDITABLE_TEXT_BYTES + 1;
    let mut large_ops = Vec::new();
    let large = block_on(open_workspace_file_with(
        session,
        "logs/huge.txt".into(),
        Some(oversize),
        true,
        |_path, op| {
            large_ops.push(op);
            async {
                Ok(FilesystemResponse::Stat {
                    entry: entry("logs/huge.txt", oversize, "big-v1"),
                })
            }
        },
    ))
    .expect("oversize text falls back to stat");
    assert_eq!(large_ops, vec![FilesystemOperation::Stat]);
    assert!(!large.file.is_text);
    assert_eq!(large.file.size, oversize);
}
