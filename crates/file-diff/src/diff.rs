use similar::{ChangeTag, TextDiff};
use std::{io, time::Duration};

pub(crate) const MAX_PATCH_BYTES: usize = 65_536;
// Past the deadline the line matching turns approximate, so a pathological pair still answers.
const DEADLINE: Duration = Duration::from_secs(5);
const STATS_DEADLINE: Duration = Duration::from_millis(250);
const HEADER: &str = "diff --git a/before b/after\n";

/// Per-file line diff summary computed without allocating a unified patch string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LineStats {
    pub added: u32,
    pub removed: u32,
    pub is_binary: bool,
}

/// Returns the patch in `git diff` format and whether it was cut at the size bound.
pub async fn unified(left: &[u8], right: &[u8]) -> io::Result<(String, bool)> {
    let (left, right) = (left.to_vec(), right.to_vec());
    tokio::task::spawn_blocking(move || patch(&left, &right))
        .await
        .map_err(io::Error::other)
}

/// Counts inserted and deleted lines between two byte buffers within a bounded deadline.
pub fn line_stats(left: &[u8], right: &[u8]) -> LineStats {
    if left == right {
        return LineStats::default();
    }
    if is_binary(left) || is_binary(right) {
        return LineStats {
            added: 0,
            removed: 0,
            is_binary: true,
        };
    }
    let (before, after) = (
        String::from_utf8_lossy(left),
        String::from_utf8_lossy(right),
    );
    // Bytes that differ only where lossy UTF-8 decodes identically count as binary diffs.
    if before == after {
        return LineStats {
            added: 0,
            removed: 0,
            is_binary: true,
        };
    }
    let diff = TextDiff::configure()
        .timeout(STATS_DEADLINE)
        .diff_lines(before.as_ref(), after.as_ref());
    let mut added = 0_u32;
    let mut removed = 0_u32;
    for change in diff.iter_all_changes() {
        match change.tag() {
            ChangeTag::Insert => added = added.saturating_add(1),
            ChangeTag::Delete => removed = removed.saturating_add(1),
            ChangeTag::Equal => {}
        }
    }
    LineStats {
        added,
        removed,
        is_binary: false,
    }
}

fn patch(left: &[u8], right: &[u8]) -> (String, bool) {
    if left == right {
        return (String::new(), false);
    }
    let (before, after) = (
        String::from_utf8_lossy(left),
        String::from_utf8_lossy(right),
    );
    // Git's rule for binary content; bytes that only differ where they are not text count too.
    if is_binary(left) || is_binary(right) || before == after {
        return (
            format!("{HEADER}Binary files a/before and b/after differ\n"),
            false,
        );
    }
    let diff = TextDiff::configure()
        .timeout(DEADLINE)
        .diff_lines(before.as_ref(), after.as_ref());
    let mut text = format!(
        "{HEADER}{}",
        diff.unified_diff().header("a/before", "b/after")
    );
    let is_truncated = text.len() > MAX_PATCH_BYTES;
    text.truncate(text.floor_char_boundary(MAX_PATCH_BYTES));
    (text, is_truncated)
}

fn is_binary(content: &[u8]) -> bool {
    content.iter().take(8000).any(|byte| *byte == 0)
}
