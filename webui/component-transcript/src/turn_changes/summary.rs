use std::collections::{BTreeMap, VecDeque};

use gatehouse_webui_api::TurnCheckpoint;
use gatehouse_wire::GitFileStat;

pub(crate) const MAX_AUTO_FETCH_TURNS: usize = 12;
pub(crate) const MAX_VISIBLE_FILE_CHIPS: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TurnDiffSummary {
    pub paths: Vec<String>,
    pub stats: Vec<GitFileStat>,
    pub total_added: u32,
    pub total_removed: u32,
    pub is_truncated: bool,
    pub is_stats_partial: bool,
}

impl TurnDiffSummary {
    /// Builds a turn diff summary from a `GitResult::Files` payload, returning `None` when empty.
    pub(crate) fn from_git_result(
        paths: Vec<String>,
        is_truncated: bool,
        stats: Vec<GitFileStat>,
    ) -> Option<Self> {
        if paths.is_empty() {
            return None;
        }
        let total_added = stats
            .iter()
            .fold(0_u32, |acc, item| acc.saturating_add(item.added));
        let total_removed = stats
            .iter()
            .fold(0_u32, |acc, item| acc.saturating_add(item.removed));
        let is_stats_partial = is_truncated || (!stats.is_empty() && stats.len() < paths.len());
        Some(Self {
            paths,
            stats,
            total_added,
            total_removed,
            is_truncated,
            is_stats_partial,
        })
    }

    pub(crate) fn stat_for(&self, path: &str) -> Option<&GitFileStat> {
        self.stats.iter().find(|stat| stat.path == path)
    }

    /// Returns up to 3 top paths (prioritizing largest line churn when stats exist) and overflow count.
    pub(crate) fn top_paths(&self) -> (Vec<&str>, usize) {
        let mut ranked: Vec<(&str, u32)> = self
            .paths
            .iter()
            .map(|path| {
                let churn = self
                    .stat_for(path)
                    .map_or(0, |s| s.added.saturating_add(s.removed));
                (path.as_str(), churn)
            })
            .collect();
        if !self.stats.is_empty() {
            ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        }
        let overflow = ranked.len().saturating_sub(MAX_VISIBLE_FILE_CHIPS);
        let top = ranked
            .into_iter()
            .take(MAX_VISIBLE_FILE_CHIPS)
            .map(|(path, _)| path)
            .collect();
        (top, overflow)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TurnDiffState {
    Loaded(TurnDiffSummary),
    Empty,
    Unavailable,
}

/// Returns true when `sequence` is among the newest `MAX_AUTO_FETCH_TURNS` checkpoints with changes.
pub(crate) fn is_within_auto_fetch_window(
    checkpoints: &BTreeMap<u64, TurnCheckpoint>,
    sequence: u64,
) -> bool {
    checkpoints
        .iter()
        .rev()
        .filter(|(_, cp)| cp.has_workspace_changeset)
        .take(MAX_AUTO_FETCH_TURNS)
        .any(|(seq, _)| *seq == sequence)
}

/// Picks the next turn sequence to fetch: manual user requests first, then newest auto-fetch turns.
pub(crate) fn next_turn_to_fetch(
    checkpoints: &BTreeMap<u64, TurnCheckpoint>,
    cache: &BTreeMap<u64, TurnDiffState>,
    manual_queue: &mut VecDeque<u64>,
    is_forbidden: bool,
) -> Option<u64> {
    if is_forbidden {
        return None;
    }
    while let Some(seq) = manual_queue.pop_front() {
        if !cache.contains_key(&seq)
            && checkpoints
                .get(&seq)
                .is_some_and(|cp| cp.has_workspace_changeset)
        {
            return Some(seq);
        }
    }
    checkpoints
        .iter()
        .rev()
        .filter(|(_, cp)| cp.has_workspace_changeset)
        .take(MAX_AUTO_FETCH_TURNS)
        .find_map(|(seq, _)| (!cache.contains_key(seq)).then_some(*seq))
}

/// Peeks whether any turn sequence is eligible for fetching without mutating the manual queue.
pub(crate) fn has_pending_fetch(
    checkpoints: &BTreeMap<u64, TurnCheckpoint>,
    cache: &BTreeMap<u64, TurnDiffState>,
    manual_queue: &VecDeque<u64>,
    is_forbidden: bool,
) -> bool {
    if is_forbidden {
        return false;
    }
    let has_manual = manual_queue.iter().any(|seq| {
        !cache.contains_key(seq)
            && checkpoints
                .get(seq)
                .is_some_and(|cp| cp.has_workspace_changeset)
    });
    if has_manual {
        return true;
    }
    checkpoints
        .iter()
        .rev()
        .filter(|(_, cp)| cp.has_workspace_changeset)
        .take(MAX_AUTO_FETCH_TURNS)
        .any(|(seq, _)| !cache.contains_key(seq))
}
