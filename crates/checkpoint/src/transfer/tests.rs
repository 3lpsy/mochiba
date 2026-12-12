use super::*;

#[test]
fn checkpoint_parts_reject_short_reordered_repeated_and_changed_data() {
    let encoded = "A".repeat(CHECKPOINT_CHUNK_BYTES + 4);
    let workspace = PackedWorkspace(encoded);
    let manifest = workspace.manifest();
    let chunks: Vec<_> = workspace
        .encoded_bytes()
        .chunks(CHECKPOINT_CHUNK_BYTES)
        .collect();
    let new_parts = || ArchiveParts::new(manifest.clone()).unwrap();

    let mut partial = new_parts();
    assert!(partial.push(0, &chunks[0][1..]).is_err());
    assert!(partial.push(1, chunks[1]).is_err());
    partial.push(0, chunks[0]).unwrap();
    assert!(partial.push(0, chunks[0]).is_err());
    assert!(partial.finish().is_err());

    let mut altered = new_parts();
    altered.push(0, chunks[0]).unwrap();
    altered.push(1, b"BBBB").unwrap();
    assert!(altered.finish().is_err());

    let mut complete = new_parts();
    complete.push(0, chunks[0]).unwrap();
    complete.push(1, chunks[1]).unwrap();
    assert!(complete.push(2, b"").is_err());
    assert_eq!(complete.finish().unwrap(), workspace);
    assert!(
        ArchiveParts::new(ArchiveManifest {
            encoded_bytes: usize::MAX,
            ..manifest
        })
        .is_err()
    );
}
