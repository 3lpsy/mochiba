use std::collections::{BTreeMap, VecDeque};

use dioxus::prelude::*;
use gatehouse_webui_api::{ApiError, Client, TurnCheckpoint};
use gatehouse_wire::{GitResult, SessionId};

use super::summary::{TurnDiffState, TurnDiffSummary, has_pending_fetch, next_turn_to_fetch};

const UNAVAILABLE_BACKOFF_MS: [u32; 3] = [300, 750, 1_500];

/// Reactive handle to per-turn checkpoints and serialized diff summaries for a session.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct TurnDiffQueue {
    pub checkpoints: Signal<BTreeMap<u64, TurnCheckpoint>>,
    pub diff_cache: Signal<BTreeMap<u64, TurnDiffState>>,
    pub changes_forbidden: Signal<bool>,
    pub manual_load_queue: Signal<VecDeque<u64>>,
}

impl TurnDiffQueue {
    /// Queues an older or unavailable turn checkpoint for on-demand loading.
    pub(crate) fn request_load(mut self, sequence: u64) {
        if self.changes_forbidden.cloned() {
            return;
        }
        if matches!(
            self.diff_cache.read().get(&sequence),
            Some(TurnDiffState::Unavailable)
        ) {
            self.diff_cache.write().remove(&sequence);
        }
        let mut queue = self.manual_load_queue.write();
        if !queue.contains(&sequence) {
            queue.push_back(sequence);
        }
    }
}

/// Computes the next checkpoint pagination cursor and whether more pages remain.
pub(crate) fn advance_checkpoint_cursor(
    current: u64,
    page_next: Option<u64>,
    items: &[TurnCheckpoint],
) -> (u64, bool) {
    if let Some(next) = page_next
        && next > current
    {
        return (next, true);
    }
    let max_item = items
        .iter()
        .map(|item| item.sequence)
        .max()
        .unwrap_or(current);
    (current.max(max_item), false)
}

/// Fetches turn checkpoints incrementally and runs a strictly concurrency-1 diff summary worker.
pub(crate) fn use_turn_diff_queue(
    client: Client,
    session: SessionId,
    latest_completion: Memo<Option<u64>>,
) -> TurnDiffQueue {
    let checkpoints = use_signal(BTreeMap::<u64, TurnCheckpoint>::new);
    let mut diff_cache = use_signal(BTreeMap::<u64, TurnDiffState>::new);
    let mut changes_forbidden = use_signal(|| false);
    let mut manual_load_queue = use_signal(VecDeque::<u64>::new);
    let mut is_worker_running = use_signal(|| false);
    let next_cursor = use_signal(|| 0_u64);
    let mut checkpoint_epoch = use_signal(|| 0_u64);
    let fetched_epoch = use_signal(|| 0_u64);
    let mut is_loading_checkpoints = use_signal(|| false);

    use_effect(move || {
        let _ = latest_completion();
        checkpoint_epoch += 1;
    });

    let cp_client = client.clone();
    use_effect(move || {
        let target = checkpoint_epoch();
        if changes_forbidden() || is_loading_checkpoints() || target <= *fetched_epoch.peek() {
            return;
        }
        is_loading_checkpoints.set(true);
        let api = cp_client.clone();
        spawn(async move {
            sync_checkpoints(
                &api,
                session,
                checkpoint_epoch,
                fetched_epoch,
                next_cursor,
                checkpoints,
                changes_forbidden,
            )
            .await;
            is_loading_checkpoints.set(false);
        });
    });

    use_effect(move || {
        let has_work = has_pending_fetch(
            &checkpoints.read(),
            &diff_cache.read(),
            &manual_load_queue.read(),
            changes_forbidden(),
        );
        if !has_work || is_worker_running() {
            return;
        }
        is_worker_running.set(true);
        let api = client.clone();
        spawn(async move {
            loop {
                if changes_forbidden() {
                    break;
                }
                let next_seq = {
                    let cps = checkpoints.read();
                    let cache = diff_cache.read();
                    let mut manual = manual_load_queue.write();
                    next_turn_to_fetch(&cps, &cache, &mut manual, false)
                };
                let Some(seq) = next_seq else {
                    break;
                };
                let state = fetch_turn_summary(&api, session, seq, &mut changes_forbidden).await;
                if let Some(resolved) = state {
                    diff_cache.write().insert(seq, resolved);
                }
            }
            is_worker_running.set(false);
        });
    });

    TurnDiffQueue {
        checkpoints,
        diff_cache,
        changes_forbidden,
        manual_load_queue,
    }
}

async fn sync_checkpoints(
    api: &Client,
    session: SessionId,
    checkpoint_epoch: Signal<u64>,
    mut fetched_epoch: Signal<u64>,
    mut next_cursor: Signal<u64>,
    mut checkpoints: Signal<BTreeMap<u64, TurnCheckpoint>>,
    mut changes_forbidden: Signal<bool>,
) {
    loop {
        if changes_forbidden() {
            break;
        }
        let run_epoch = *checkpoint_epoch.peek();
        let mut cursor = *next_cursor.peek();
        loop {
            match api.checkpoints(session, cursor).await {
                Ok(page) => {
                    let (updated_cursor, has_more) =
                        advance_checkpoint_cursor(cursor, page.next, &page.items);
                    if !page.items.is_empty() {
                        let mut map = checkpoints.write();
                        for item in page.items {
                            map.insert(item.sequence, item);
                        }
                    }
                    if updated_cursor > cursor {
                        cursor = updated_cursor;
                        next_cursor.set(cursor);
                    }
                    if !has_more {
                        break;
                    }
                }
                Err(ApiError::Forbidden) => {
                    changes_forbidden.set(true);
                    break;
                }
                Err(_) => break,
            }
        }
        fetched_epoch.set(run_epoch);
        if *checkpoint_epoch.peek() == run_epoch {
            break;
        }
    }
}

async fn fetch_turn_summary(
    client: &Client,
    session: SessionId,
    sequence: u64,
    changes_forbidden: &mut Signal<bool>,
) -> Option<TurnDiffState> {
    let mut delays = UNAVAILABLE_BACKOFF_MS.iter().copied();
    loop {
        match client.checkpoint_changes(session, sequence, None).await {
            Ok(GitResult::Files {
                paths,
                is_truncated,
                stats,
            }) => {
                return Some(
                    TurnDiffSummary::from_git_result(paths, is_truncated, stats)
                        .map_or(TurnDiffState::Empty, TurnDiffState::Loaded),
                );
            }
            Err(ApiError::Forbidden) => {
                changes_forbidden.set(true);
                return None;
            }
            Err(ApiError::Unavailable) => {
                let Some(delay) = delays.next() else {
                    return Some(TurnDiffState::Unavailable);
                };
                gloo_timers::future::TimeoutFuture::new(delay).await;
            }
            Ok(_) | Err(_) => return Some(TurnDiffState::Unavailable),
        }
    }
}
