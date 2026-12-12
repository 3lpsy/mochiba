use super::{
    common::{is_auth_or_access_failure, json_event, resync_event, revoked_event},
    cursor::format_session_event_id,
    session::SessionStreamState,
};
use mochiba_sessions::{SessionEvents as _, SessionMessages as _};
use mochiba_state::streams::SessionSignal;
use serde_json::json;

const EVENT_PAGE_SIZE: usize = 100;
const MAX_EVENT_CATCHUP_PAGES: usize = 20;
const MAX_MESSAGE_CATCHUP_PAGES: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CatchupPhase {
    Idle,
    Events { pages: usize },
    Messages { pages: usize },
}

/// Incremental single-page catch-up state bounding per-stream buffered memory.
pub(super) struct SessionCatchup {
    phase: CatchupPhase,
    hit_limit: bool,
    emit_lag_resync: bool,
}

impl SessionCatchup {
    pub(super) fn start_all(is_lag_recovery: bool) -> Self {
        Self {
            phase: CatchupPhase::Events { pages: 0 },
            hit_limit: false,
            emit_lag_resync: is_lag_recovery,
        }
    }

    pub(super) fn is_active(&self) -> bool {
        !matches!(self.phase, CatchupPhase::Idle)
    }

    pub(super) fn restart_all(&mut self, is_lag_recovery: bool) {
        self.phase = CatchupPhase::Events { pages: 0 };
        self.hit_limit = false;
        self.emit_lag_resync |= is_lag_recovery;
    }

    pub(super) fn start_events(&mut self) {
        if !matches!(self.phase, CatchupPhase::Events { .. }) {
            self.phase = CatchupPhase::Events { pages: 0 };
            self.hit_limit = false;
        }
    }

    pub(super) fn start_messages(&mut self) {
        if matches!(self.phase, CatchupPhase::Idle) {
            self.phase = CatchupPhase::Messages { pages: 0 };
            self.hit_limit = false;
        }
    }

    pub(super) fn reset_idle(&mut self) {
        self.phase = CatchupPhase::Idle;
        self.hit_limit = false;
        self.emit_lag_resync = false;
    }
}

/// Advances catch-up by at most one store page so `state.pending` stays strictly bounded.
pub(super) async fn step_catchup(state: &mut SessionStreamState) {
    match state.catchup.phase {
        CatchupPhase::Idle => {}
        CatchupPhase::Events { pages } => step_event_page(state, pages).await,
        CatchupPhase::Messages { pages } => step_message_page(state, pages).await,
    }
}

async fn step_event_page(state: &mut SessionStreamState, pages: usize) {
    let events = match state
        .server
        .session_events(&state.actor, &state.session_key, state.event_cursor)
        .await
    {
        Ok(events) => events,
        Err(err) if is_auth_or_access_failure(err) => {
            state.pending.clear();
            state.pending.push_back(revoked_event());
            state.closing = true;
            state.catchup.reset_idle();
            return;
        }
        Err(_) => {
            state.catchup.reset_idle();
            state.pending.push_back(resync_event("unavailable"));
            return;
        }
    };
    let count = events.len();
    for ev in events {
        if ev.sequence > state.event_cursor {
            state.event_cursor = ev.sequence;
            let id = format_session_event_id(state.event_cursor, state.msg_cursor);
            state
                .pending
                .push_back(json_event("session_event", Some(id), &ev));
        }
    }
    if count < EVENT_PAGE_SIZE {
        state.catchup.phase = CatchupPhase::Messages { pages: 0 };
    } else if pages + 1 >= MAX_EVENT_CATCHUP_PAGES {
        state.catchup.hit_limit = true;
        state.catchup.phase = CatchupPhase::Messages { pages: 0 };
    } else {
        state.catchup.phase = CatchupPhase::Events { pages: pages + 1 };
    }
}

async fn step_message_page(state: &mut SessionStreamState, pages: usize) {
    let after = (state.msg_cursor > 0).then_some(state.msg_cursor);
    let page = match state
        .server
        .session_messages(&state.actor, state.session_id, after)
        .await
    {
        Ok(page) => page,
        Err(err) if is_auth_or_access_failure(err) => {
            state.pending.clear();
            state.pending.push_back(revoked_event());
            state.closing = true;
            state.catchup.reset_idle();
            return;
        }
        Err(_) => {
            state.catchup.reset_idle();
            state.pending.push_back(resync_event("unavailable"));
            return;
        }
    };
    for msg in page.items {
        if msg.sequence > state.msg_cursor {
            state.msg_cursor = msg.sequence;
            let id = format_session_event_id(state.event_cursor, state.msg_cursor);
            state
                .pending
                .push_back(json_event("message", Some(id), &msg));
        }
    }
    if page.next.is_none() {
        finish_catchup(state);
    } else if pages + 1 >= MAX_MESSAGE_CATCHUP_PAGES {
        state.catchup.hit_limit = true;
        finish_catchup(state);
    } else {
        state.catchup.phase = CatchupPhase::Messages { pages: pages + 1 };
    }
}

fn finish_catchup(state: &mut SessionStreamState) {
    let hit_limit = state.catchup.hit_limit;
    let emit_lag = state.catchup.emit_lag_resync;
    state.catchup.reset_idle();
    if hit_limit {
        state.pending.push_back(resync_event("catchup_limit"));
    } else if emit_lag {
        state.pending.push_back(resync_event("lagged"));
    }
}

pub(super) fn handle_signal(state: &mut SessionStreamState, signal: SessionSignal) {
    match signal {
        SessionSignal::Event(ev) => {
            if ev.sequence <= state.event_cursor {
                return;
            }
            if ev.sequence == state.event_cursor.saturating_add(1) {
                state.event_cursor = ev.sequence;
                let id = format_session_event_id(state.event_cursor, state.msg_cursor);
                state
                    .pending
                    .push_back(json_event("session_event", Some(id), &ev));
            } else {
                // Never jump event_cursor past a gap; drain sequentially from the store.
                state.catchup.start_events();
            }
        }
        SessionSignal::Message(msg) => {
            if msg.sequence <= state.msg_cursor {
                return;
            }
            if msg.sequence == state.msg_cursor.saturating_add(1) {
                state.msg_cursor = msg.sequence;
                let id = format_session_event_id(state.event_cursor, state.msg_cursor);
                state
                    .pending
                    .push_back(json_event("message", Some(id), &msg));
            } else {
                // Drain intervening messages sequentially without jumping msg_cursor.
                state.catchup.start_messages();
            }
        }
        SessionSignal::MessageStatus {
            sequence,
            command_id,
            delivery_status,
            rejection_reason,
        } => {
            let id = format_session_event_id(state.event_cursor, state.msg_cursor);
            state.pending.push_back(json_event(
                "message_status",
                Some(id),
                &json!({
                    "sequence": sequence,
                    "command_id": command_id,
                    "delivery_status": delivery_status,
                    "rejection_reason": rejection_reason,
                }),
            ));
        }
        SessionSignal::Status {
            status,
            failure_reason,
            last_sequence,
            end_status,
        } => {
            let id = format_session_event_id(state.event_cursor, state.msg_cursor);
            state.pending.push_back(json_event(
                "session_status",
                Some(id),
                &json!({
                    "status": status,
                    "failure_reason": failure_reason,
                    "last_sequence": last_sequence,
                    "end_status": end_status,
                }),
            ));
        }
    }
}
