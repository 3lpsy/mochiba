use crate::diff::MAX_PATCH_BYTES;
use crate::{LineStats, line_stats, unified};

#[tokio::test]
async fn a_changed_line_gives_a_git_style_hunk() {
    let (patch, is_truncated) = unified(b"one\ntwo\nthree\n", b"one\n2\nthree")
        .await
        .unwrap();
    assert!(!is_truncated);
    assert_eq!(
        patch,
        "diff --git a/before b/after\n--- a/before\n+++ b/after\n@@ -1,3 +1,3 @@\n one\n-two\n-three\n+2\n+three\n\\ No newline at end of file\n"
    );
}

#[tokio::test]
async fn a_new_file_starts_at_line_zero_and_equal_content_is_empty() {
    let (patch, _) = unified(b"", b"first\n").await.unwrap();
    assert!(patch.ends_with("@@ -0,0 +1 @@\n+first\n"), "{patch}");
    assert_eq!(unified(b"same", b"same").await.unwrap().0, "");
}

#[tokio::test]
async fn binary_content_and_oversized_patches_stay_bounded() {
    let (patch, _) = unified(b"a\0b", b"a\0c").await.unwrap();
    assert!(patch.ends_with("Binary files a/before and b/after differ\n"));
    let large = "line\n".repeat(40_000);
    let (patch, is_truncated) = unified(b"", large.as_bytes()).await.unwrap();
    assert!(is_truncated);
    assert_eq!(patch.len(), MAX_PATCH_BYTES);
}

#[test]
fn line_stats_counts_additions_deletions_and_mixed_edits() {
    assert_eq!(
        line_stats(b"", b"one\ntwo\nthree\n"),
        LineStats {
            added: 3,
            removed: 0,
            is_binary: false,
        }
    );
    assert_eq!(
        line_stats(b"one\ntwo\n", b""),
        LineStats {
            added: 0,
            removed: 2,
            is_binary: false,
        }
    );
    assert_eq!(
        line_stats(b"alpha\nbeta\ngamma\n", b"alpha\nbeta-2\ndelta\ngamma\n"),
        LineStats {
            added: 2,
            removed: 1,
            is_binary: false,
        }
    );
}

#[test]
fn line_stats_handles_identical_utf8_and_binary_buffers() {
    assert_eq!(
        line_stats(b"unchanged\nline\n", b"unchanged\nline\n"),
        LineStats {
            added: 0,
            removed: 0,
            is_binary: false,
        }
    );
    assert_eq!(
        line_stats("héllo\n世界\n".as_bytes(), "héllo\n世界!\n🚀\n".as_bytes()),
        LineStats {
            added: 2,
            removed: 1,
            is_binary: false,
        }
    );
    assert_eq!(
        line_stats(b"a\0b", b"a\0c"),
        LineStats {
            added: 0,
            removed: 0,
            is_binary: true,
        }
    );
    assert_eq!(
        line_stats(b"plain\n", b"\x89PNG\r\n\x1a\n\0data"),
        LineStats {
            added: 0,
            removed: 0,
            is_binary: true,
        }
    );
    assert_eq!(
        line_stats(&[0xff, 0xfe], &[0xfe, 0xff]),
        LineStats {
            added: 0,
            removed: 0,
            is_binary: true,
        }
    );
}
