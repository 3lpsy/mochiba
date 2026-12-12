use super::AttachmentStore;
use gatehouse_wire::{RequestId, SessionId};
use std::time::Duration;

#[tokio::test]
async fn attachment_store_writes_reads_ranges_and_cleans_temps() {
    let dir = tempfile::tempdir().unwrap();
    let store = AttachmentStore::new(dir.path().join("attachments")).unwrap();
    let session = SessionId::new();
    let id = RequestId::new();

    let mut staged = store.begin_blob(session, 1024).await.unwrap();
    staged.write_chunk(b"hello ").await.unwrap();
    staged.write_chunk(b"world").await.unwrap();
    let finished = staged.finish().await.unwrap();
    assert_eq!(finished.byte_size, 11);
    assert_eq!(finished.prefix, b"hello world");
    assert_eq!(finished.sha256, crate::digest(b"hello world"));
    finished
        .commit(&store.blob_path(session, id))
        .await
        .unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let dir_mode = std::fs::metadata(store.session_dir(session))
            .unwrap()
            .mode()
            & 0o777;
        let file_mode = std::fs::metadata(store.blob_path(session, id))
            .unwrap()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);
        assert_eq!(file_mode, 0o600);
    }

    let (chunk, total) = store.read_blob_range(session, id, 6, 100).await.unwrap();
    assert_eq!(total, 11);
    assert_eq!(chunk, b"world");

    // Exceeding max_bytes rejects mid-stream and drops temp file cleanly.
    let mut too_big = store.begin_blob(session, 4).await.unwrap();
    assert!(too_big.write_chunk(b"12345").await.is_err());
    drop(too_big);

    // Stale temp file sweep removes orphaned .tmp-* files.
    let stale = store.session_dir(session).join(".tmp-stale");
    std::fs::write(&stale, b"orphan").unwrap();
    assert_eq!(store.sweep_stale_temps(Duration::ZERO).unwrap(), 1);
    assert!(!stale.exists());

    store.remove_attachment(session, id).await.unwrap();
    assert!(store.open_blob(session, id).await.is_err());
}
