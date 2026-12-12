use super::{
    common::{is_auth_or_access_failure, json_event, resync_event, revoked_event},
    terminal::TerminalStreamState,
};
use axum::response::sse::Event;
use mochiba_state::streams::TerminalSignal;
use mochiba_terminal::TerminalService as _;
use serde_json::json;

const MAX_TERMINAL_CATCHUP_PAGES: usize = 512;

/// Incremental single-page terminal catch-up state bounding memory to one 32 KiB page.
#[allow(clippy::struct_excessive_bools)]
pub(super) struct TerminalCatchup {
    pub active: bool,
    pages: usize,
    emit_state: bool,
    emit_lag_resync: bool,
    history_lost: bool,
    is_running: bool,
    is_closed: bool,
}

impl TerminalCatchup {
    pub(super) fn start(emit_state: bool, is_lag_recovery: bool) -> Self {
        Self {
            active: true,
            pages: 0,
            emit_state,
            emit_lag_resync: is_lag_recovery,
            history_lost: false,
            is_running: false,
            is_closed: false,
        }
    }

    pub(super) fn trigger(&mut self, emit_state: bool, is_lag_recovery: bool) {
        if self.active {
            self.emit_state |= emit_state;
            self.emit_lag_resync |= is_lag_recovery;
        } else {
            *self = Self::start(emit_state, is_lag_recovery);
        }
    }

    pub(super) fn reset_idle(&mut self) {
        self.active = false;
        self.pages = 0;
        self.emit_state = false;
        self.emit_lag_resync = false;
        self.history_lost = false;
    }
}

/// Fetches at most one 32 KiB page from terminal history into `state.pending`.
pub(super) async fn step_terminal_catchup(state: &mut TerminalStreamState) {
    if !state.catchup.active {
        return;
    }
    let prev = state.cursor;
    let page = match state
        .server
        .terminal_output(&state.actor, &state.session_key, state.terminal_id, prev)
        .await
    {
        Ok(page) => page,
        Err(err) if is_auth_or_access_failure(err) => {
            state.pending.clear();
            state.pending.push_back(revoked_event());
            state.catchup.reset_idle();
            state.closing = true;
            return;
        }
        Err(_) => {
            state.catchup.reset_idle();
            state.pending.push_back(resync_event("unavailable"));
            return;
        }
    };
    state.catchup.history_lost |= page.history_lost;
    state.catchup.is_running = page.is_running;
    state.catchup.is_closed = page.is_closed;
    state.catchup.pages += 1;

    let has_chunks = !page.chunks.is_empty();
    for chunk in page.chunks {
        if chunk.sequence > state.cursor {
            state.cursor = chunk.sequence;
            state.pending.push_back(json_event(
                "terminal_output",
                Some(chunk.sequence.to_string()),
                &chunk,
            ));
        }
    }

    let exhausted = !has_chunks || page.next <= prev || page.is_closed;
    let hit_limit = !exhausted && state.catchup.pages >= MAX_TERMINAL_CATCHUP_PAGES;
    if exhausted || hit_limit {
        let emit_state = state.catchup.emit_state;
        let emit_lag = state.catchup.emit_lag_resync;
        let history_lost = state.catchup.history_lost;
        let is_running = state.catchup.is_running;
        let is_closed = state.catchup.is_closed;
        state.catchup.reset_idle();
        if emit_state || history_lost || is_closed {
            state.pending.push_back(terminal_state_event(
                is_running,
                is_closed,
                state.cursor,
                history_lost,
            ));
        }
        if hit_limit {
            state.pending.push_back(resync_event("catchup_limit"));
        } else if emit_lag && !is_closed {
            state.pending.push_back(resync_event("lagged"));
        }
        if is_closed {
            state.closing = true;
        }
    }
}

pub(super) fn handle_signal(state: &mut TerminalStreamState, signal: TerminalSignal) {
    match signal {
        TerminalSignal::Output(chunk) => {
            if chunk.sequence <= state.cursor {
                return;
            }
            if chunk.sequence == state.cursor.saturating_add(1) {
                state.cursor = chunk.sequence;
                state.pending.push_back(json_event(
                    "terminal_output",
                    Some(chunk.sequence.to_string()),
                    &chunk,
                ));
            } else {
                // Never advance cursor past missing chunks; drain sequentially from history.
                state.catchup.trigger(false, false);
            }
        }
        TerminalSignal::State {
            is_running,
            is_closed,
            next,
            history_lost,
        } => {
            if next > state.cursor {
                state.catchup.trigger(true, false);
                return;
            }
            state.pending.push_back(terminal_state_event(
                is_running,
                is_closed,
                state.cursor,
                history_lost,
            ));
            if is_closed {
                state.closing = true;
            }
        }
    }
}

fn terminal_state_event(is_running: bool, is_closed: bool, next: u64, history_lost: bool) -> Event {
    json_event(
        "terminal_state",
        Some(next.to_string()),
        &json!({
            "is_running": is_running,
            "is_closed": is_closed,
            "next": next,
            "history_lost": history_lost,
        }),
    )
}
