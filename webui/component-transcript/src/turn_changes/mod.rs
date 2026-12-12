//! Per-turn changed-file summary cards and serialized checkpoint diff fetcher.

mod card;
mod queue;
mod summary;

pub(crate) use card::TurnChangesCard;
#[cfg(test)]
pub(crate) use queue::advance_checkpoint_cursor;
pub(crate) use queue::{TurnDiffQueue, use_turn_diff_queue};
pub(crate) use summary::is_within_auto_fetch_window;
#[cfg(test)]
pub(crate) use summary::{
    MAX_AUTO_FETCH_TURNS, TurnDiffState, TurnDiffSummary, next_turn_to_fetch,
};
