use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use dioxus::prelude::*;
use gatehouse_webui_api::{
    ApiError, Client, TerminalInput, TerminalOpen, TerminalOutput, TerminalResize,
};
use gatehouse_wire::{RequestId, SessionId};

use crate::screen::Span;
use crate::stream::{TerminalStateUpdate, apply_terminal_output};

pub(crate) struct TerminalSignals {
    pub content: Signal<Vec<Vec<Span>>>,
    pub has_output_gap: Signal<bool>,
    pub status: Signal<String>,
    pub connected: Signal<bool>,
    pub retry: Signal<bool>,
    pub can_retry: Signal<bool>,
    pub pending: Signal<VecDeque<Vec<u8>>>,
    pub live_stream: Signal<bool>,
}

pub(super) struct SessionCursor {
    pub after: u64,
    pub size: (u16, u16),
    pub can_resize: bool,
    pub has_gap: bool,
}

pub(super) async fn open_or_restore(
    client: &Client,
    session: SessionId,
    terminal_id: RequestId,
    is_restored: bool,
    signals: &mut TerminalSignals,
) -> Option<Option<TerminalOutput>> {
    loop {
        if is_restored {
            match client.terminal_output(session, terminal_id, 0).await {
                Err(ApiError::NotFound) => {
                    signals
                        .status
                        .set("Shell expired. Close this tab or open a new terminal.".into());
                    return None;
                }
                Err(ApiError::Unsupported) => {
                    signals.status.set(crate::view::UNSUPPORTED_STATUS.into());
                    return None;
                }
                Err(error) => {
                    let (message, is_retryable) = crate::view::terminal_error_state(error, false);
                    signals.status.set(message);
                    if !is_retryable {
                        return None;
                    }
                    signals.can_retry.set(true);
                    await_retry(signals.retry).await;
                    signals.can_retry.set(false);
                    continue;
                }
                Ok(page) => return Some(Some(page)),
            }
        }
        let result = client
            .terminal_open(
                session,
                &TerminalOpen {
                    terminal_id,
                    columns: 80,
                    rows: 14,
                },
            )
            .await;
        if let Err(err) = result {
            if matches!(err, ApiError::Unsupported) {
                signals.status.set(crate::view::UNSUPPORTED_STATUS.into());
                return None;
            }
            if matches!(err, ApiError::Conflict)
                && let Ok(output) = client.terminal_output(session, terminal_id, 0).await
                && !output.is_running
            {
                return Some(Some(output));
            }
            let (message, is_retryable) = crate::view::terminal_error_state(err, false);
            signals.status.set(message);
            if !is_retryable {
                return None;
            }
            signals.can_retry.set(true);
            await_retry(signals.retry).await;
            signals.can_retry.set(false);
            continue;
        }
        return Some(None);
    }
}

pub(super) async fn flush_io(
    client: &Client,
    session: SessionId,
    terminal_id: RequestId,
    cursor: &mut SessionCursor,
    parser: &Rc<RefCell<vt100::Parser>>,
    signals: &mut TerminalSignals,
) -> Result<(bool, bool), (ApiError, bool)> {
    let mut is_resized = false;
    if cursor.can_resize
        && let Some(requested) = crate::sizing::dimensions(terminal_id)
        && cursor.size != requested
    {
        client
            .terminal_resize(
                session,
                terminal_id,
                &TerminalResize {
                    request_id: RequestId::new(),
                    columns: requested.0,
                    rows: requested.1,
                },
            )
            .await
            .map_err(|err| (err, false))?;
        cursor.size = requested;
        is_resized = true;
        parser
            .borrow_mut()
            .screen_mut()
            .set_size(cursor.size.1, cursor.size.0);
        signals
            .content
            .set(crate::screen::render(parser.borrow().screen()));
    }
    let input = if signals.pending.peek().is_empty() {
        None
    } else {
        signals.pending.write().pop_front()
    };
    let is_typing = input.is_some();
    if let Some(bytes) = input {
        client
            .terminal_input(
                session,
                terminal_id,
                &TerminalInput {
                    request_id: RequestId::new(),
                    bytes,
                },
            )
            .await
            .map_err(|err| (err, true))?;
    }
    Ok((is_resized, is_typing))
}

pub(super) fn apply_page_to_signals(
    page: &TerminalOutput,
    cursor: &mut SessionCursor,
    parser: &Rc<RefCell<vt100::Parser>>,
    signals: &mut TerminalSignals,
    is_resized: bool,
) -> bool {
    let update = apply_terminal_output(
        &mut cursor.after,
        &mut parser.borrow_mut(),
        &mut cursor.has_gap,
        page,
    );
    if update.is_dirty || is_resized {
        signals
            .content
            .set(crate::screen::render(parser.borrow().screen()));
    }
    apply_state_update(update, cursor, signals)
}

pub(super) fn apply_state_update(
    update: TerminalStateUpdate,
    cursor: &mut SessionCursor,
    signals: &mut TerminalSignals,
) -> bool {
    let is_running = update.is_running();
    cursor.can_resize = is_running;
    if *signals.connected.peek() != is_running {
        signals.connected.set(is_running);
    }
    if !is_running && !signals.pending.peek().is_empty() {
        signals.pending.write().clear();
    }
    if update.has_output_gap && !*signals.has_output_gap.peek() {
        signals.has_output_gap.set(true);
    }
    if update.is_closed() {
        signals.status.set("Shell exited".into());
        return true;
    }
    let current = if is_running {
        "Connected"
    } else {
        "Reading shell output"
    };
    if signals.status.peek().as_str() != current {
        signals.status.set(current.into());
    }
    false
}

async fn await_retry(mut retry: Signal<bool>) {
    while !retry() {
        gloo_timers::future::TimeoutFuture::new(100).await;
    }
    retry.set(false);
}

pub(super) async fn pause(
    error: ApiError,
    signals: &mut TerminalSignals,
    is_input_uncertain: bool,
) -> bool {
    signals.connected.set(false);
    signals.pending.write().clear();
    let (message, is_retryable) = crate::view::terminal_error_state(error, is_input_uncertain);
    signals.status.set(message);
    if !is_retryable {
        signals.can_retry.set(false);
        return false;
    }
    signals.can_retry.set(true);
    await_retry(signals.retry).await;
    signals.status.set("Reconnecting…".into());
    true
}
