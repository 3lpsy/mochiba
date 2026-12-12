use axum::{
    Json,
    extract::{Path, Query, State},
};
use gatehouse_wire::{GitFileStat, GitResult, SessionAction, SessionId};
use mochiba_checkpoint::{CheckpointFile, PackedWorkspace};
use mochiba_conversations::{
    ConversationCheckpointsArchive, ConversationCheckpointsLegacy, ConversationCheckpointsRecords,
};
use mochiba_extractors::Actor;
use mochiba_state::{Gatehouse, ServerError};
use mochiba_workspaces::WorkspaceBindings;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

const MAX_CHANGED_PATHS: usize = 256;
const MAX_STATS_FILES: usize = 64;
const MAX_STATS_TOTAL_BYTES: usize = 4 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct File {
    path: Option<String>,
}

pub async fn changes(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path((id, sequence)): Path<(SessionId, u64)>,
    Query(file): Query<File>,
) -> Result<Json<GitResult>, ServerError> {
    let session = server
        .checkpoint_access(&actor, id, SessionAction::BrowseFiles)
        .await?;
    server
        .checkpoint_access(&actor, id, SessionAction::Observe)
        .await?;
    if sequence == 0
        || file
            .path
            .as_deref()
            .is_some_and(|p| !mochiba_checkpoint::is_checkpoint_path(p))
    {
        return Err(ServerError::Invalid);
    }
    server
        .ensure_session_workspace_access(&actor, &session)
        .await?;
    let _permit = server
        .checkpoint_slots
        .try_acquire()
        .map_err(|_| ServerError::Unavailable)?;
    let previous = server.last_completed_before(&actor, id, sequence).await?;
    let before = snapshot(&server, id, previous).await?;
    let after = snapshot(&server, id, sequence).await?;
    let Some(target_path) = file.path else {
        // Unpack archives and compute bounded line stats off the async runtime.
        let result = tokio::task::spawn_blocking(move || {
            let old = before.unpack().map_err(|_| ServerError::Unavailable)?;
            let new = after.unpack().map_err(|_| ServerError::Unavailable)?;
            summarize_changes(&old, &new, MAX_STATS_FILES, MAX_STATS_TOTAL_BYTES)
        })
        .await
        .map_err(|_| ServerError::Unavailable)??;
        return Ok(Json(result));
    };
    let (old, new) = tokio::task::spawn_blocking(move || {
        Ok::<_, ServerError>((
            before.unpack().map_err(|_| ServerError::Unavailable)?,
            after.unpack().map_err(|_| ServerError::Unavailable)?,
        ))
    })
    .await
    .map_err(|_| ServerError::Unavailable)??;
    let left = old.get(&target_path);
    let right = new.get(&target_path);
    if left == right {
        return Err(ServerError::NotFound);
    }
    let metadata = (file_mode(left), file_mode(right));
    let left = contents(left)?;
    let right = contents(right)?;
    let (mut patch, is_truncated) = mochiba_file_diff::unified(&left, &right)
        .await
        .map_err(|_| ServerError::Unavailable)?;
    if metadata.0 != metadata.1 {
        patch.insert_str(
            0,
            &format!("old mode {}\nnew mode {}\n", metadata.0, metadata.1),
        );
    }
    Ok(Json(GitResult::Patch {
        patch,
        is_truncated,
    }))
}

fn summarize_changes(
    old: &BTreeMap<String, CheckpointFile>,
    new: &BTreeMap<String, CheckpointFile>,
    max_stats_files: usize,
    max_stats_bytes: usize,
) -> Result<GitResult, ServerError> {
    let mut paths = old
        .keys()
        .chain(new.keys())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|p| old.get(*p) != new.get(*p))
        .cloned()
        .collect::<Vec<_>>();
    let is_truncated = paths.len() > MAX_CHANGED_PATHS;
    paths.truncate(MAX_CHANGED_PATHS);

    let mut stats = Vec::new();
    let mut used_bytes = 0_usize;
    for path in &paths {
        if stats.len() >= max_stats_files {
            break;
        }
        let left = contents(old.get(path))?;
        let right = contents(new.get(path))?;
        let pair_bytes = left.len().saturating_add(right.len());
        if used_bytes.saturating_add(pair_bytes) > max_stats_bytes {
            continue;
        }
        used_bytes = used_bytes.saturating_add(pair_bytes);
        let line_stats = mochiba_file_diff::line_stats(&left, &right);
        stats.push(GitFileStat {
            path: path.clone(),
            added: line_stats.added,
            removed: line_stats.removed,
            is_binary: line_stats.is_binary,
        });
    }
    Ok(GitResult::Files {
        paths,
        is_truncated,
        stats,
    })
}

fn file_mode(file: Option<&CheckpointFile>) -> &'static str {
    file.map_or("absent", |f| {
        if f.is_directory {
            "directory"
        } else if f.is_executable {
            "100755"
        } else {
            "100644"
        }
    })
}

async fn snapshot(
    server: &Gatehouse,
    id: SessionId,
    sequence: u64,
) -> Result<PackedWorkspace, ServerError> {
    let (_, hash): (_, String) = server
        .document("checkpoint_files", &format!("{id}-{sequence:020}"))
        .await?;
    server.checkpoint_archive(&hash).await
}

fn contents(file: Option<&CheckpointFile>) -> Result<Vec<u8>, ServerError> {
    file.map(CheckpointFile::bytes)
        .transpose()
        .map(Option::unwrap_or_default)
        .map_err(|_| ServerError::Unavailable)
}

#[cfg(test)]
mod tests {
    use super::{MAX_CHANGED_PATHS, summarize_changes};
    use gatehouse_wire::{GitFileStat, GitResult};
    use mochiba_checkpoint::CheckpointFile;
    use std::collections::BTreeMap;

    fn text_file(body: &[u8]) -> CheckpointFile {
        CheckpointFile::new(body, false).unwrap()
    }

    #[test]
    fn summarize_changes_returns_sorted_paths_and_line_stats() {
        let old = BTreeMap::from([
            ("a.rs".into(), text_file(b"one\ntwo\n")),
            ("unchanged.rs".into(), text_file(b"same\n")),
            ("removed.txt".into(), text_file(b"bye\n")),
        ]);
        let new = BTreeMap::from([
            ("a.rs".into(), text_file(b"one\n2\nthree\n")),
            ("unchanged.rs".into(), text_file(b"same\n")),
            ("bin.dat".into(), text_file(b"\0\x01\x02")),
        ]);
        let GitResult::Files {
            paths,
            is_truncated,
            stats,
        } = summarize_changes(&old, &new, 64, 4 * 1024 * 1024).unwrap()
        else {
            panic!("expected Files");
        };
        assert!(!is_truncated);
        assert_eq!(paths, vec!["a.rs", "bin.dat", "removed.txt"]);
        assert_eq!(
            stats,
            vec![
                GitFileStat {
                    path: "a.rs".into(),
                    added: 2,
                    removed: 1,
                    is_binary: false,
                },
                GitFileStat {
                    path: "bin.dat".into(),
                    added: 0,
                    removed: 0,
                    is_binary: true,
                },
                GitFileStat {
                    path: "removed.txt".into(),
                    added: 0,
                    removed: 1,
                    is_binary: false,
                },
            ]
        );
    }

    #[test]
    fn summarize_changes_enforces_file_byte_and_path_budgets() {
        let old = BTreeMap::new();
        let mut new = BTreeMap::new();
        for i in 0..(MAX_CHANGED_PATHS + 10) {
            new.insert(format!("f{i:03}.txt"), text_file(b"hello\n"));
        }
        let GitResult::Files {
            paths,
            is_truncated,
            stats,
        } = summarize_changes(&old, &new, 3, 4 * 1024 * 1024).unwrap()
        else {
            panic!("expected Files");
        };
        assert!(is_truncated);
        assert_eq!(paths.len(), MAX_CHANGED_PATHS);
        assert_eq!(stats.len(), 3);

        // Cumulative byte budget skips oversized files while keeping them in paths.
        let large = BTreeMap::from([
            ("big.txt".into(), text_file(b"0123456789\n")),
            ("small.txt".into(), text_file(b"hi\n")),
        ]);
        let GitResult::Files { paths, stats, .. } = summarize_changes(&old, &large, 64, 8).unwrap()
        else {
            panic!("expected Files");
        };
        assert_eq!(paths, vec!["big.txt", "small.txt"]);
        assert_eq!(
            stats,
            vec![GitFileStat {
                path: "small.txt".into(),
                added: 1,
                removed: 0,
                is_binary: false,
            }]
        );
    }
}
