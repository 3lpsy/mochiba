use std::cell::RefCell;
use std::rc::Rc;

use dioxus::prelude::*;
use gatehouse_webui_api::{Client, TerminalStreamItem, parse_terminal_frame};
use gatehouse_wire::{RequestId, SessionId};

use super::io::{SessionCursor, TerminalSignals, apply_page_to_signals, apply_state_update, pause};
use crate::stream::{apply_terminal_chunk, apply_terminal_state};

const MAX_CATCHUP_PAGES: usize = 512;

pub(super) enum FrameOutcome {
    Continue,
    Reconnect,
    Closed,
    Revoked,
    Paused,
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn handle_sse_event(
    client: &Client,
    session: SessionId,
    terminal_id: RequestId,
    name: &str,
    data: &str,
    cursor: &mut SessionCursor,
    parser: &Rc<RefCell<vt100::Parser>>,
    signals: &mut TerminalSignals,
) -> FrameOutcome {
    match parse_terminal_frame(name, data) {
        Ok(Some(TerminalStreamItem::Output(chunk))) => {
            let dirty = apply_terminal_chunk(
                &mut cursor.after,
                &mut parser.borrow_mut(),
                &mut cursor.has_gap,
                &chunk,
            );
            if cursor.has_gap && !*signals.has_output_gap.peek() {
                signals.has_output_gap.set(true);
            }
            if dirty {
                signals
                    .content
                    .set(crate::screen::render(parser.borrow().screen()));
            }
            FrameOutcome::Continue
        }
        Ok(Some(TerminalStreamItem::State {
            is_running,
            is_closed,
            next,
            history_lost,
        })) => {
            let update = apply_terminal_state(
                &mut cursor.after,
                &mut cursor.has_gap,
                is_running,
                is_closed,
                next,
                history_lost,
            );
            if update.needs_catchup {
                let on_done = if update.is_closed() {
                    FrameOutcome::Closed
                } else {
                    FrameOutcome::Continue
                };
                return drain_terminal_pages(
                    client,
                    session,
                    terminal_id,
                    cursor,
                    parser,
                    signals,
                    on_done,
                )
                .await;
            }
            if apply_state_update(update, cursor, signals) {
                FrameOutcome::Closed
            } else {
                FrameOutcome::Continue
            }
        }
        Ok(Some(TerminalStreamItem::Resync)) | Err(_) => {
            drain_terminal_pages(
                client,
                session,
                terminal_id,
                cursor,
                parser,
                signals,
                FrameOutcome::Reconnect,
            )
            .await
        }
        Ok(Some(TerminalStreamItem::Revoked)) => FrameOutcome::Revoked,
        Ok(None) => FrameOutcome::Continue,
    }
}

/// Drains all available 32 KiB terminal history pages via REST up to the bounded ceiling.
pub(super) async fn drain_terminal_pages(
    client: &Client,
    session: SessionId,
    terminal_id: RequestId,
    cursor: &mut SessionCursor,
    parser: &Rc<RefCell<vt100::Parser>>,
    signals: &mut TerminalSignals,
    on_done: FrameOutcome,
) -> FrameOutcome {
    for _ in 0..MAX_CATCHUP_PAGES {
        let prev = cursor.after;
        match client.terminal_output(session, terminal_id, prev).await {
            Ok(page) => {
                if apply_page_to_signals(&page, cursor, parser, signals, false) {
                    return FrameOutcome::Closed;
                }
                if page.chunks.is_empty() || page.next <= prev {
                    return on_done;
                }
            }
            Err(err) => {
                if !pause(err, signals, false).await {
                    return FrameOutcome::Closed;
                }
                return FrameOutcome::Paused;
            }
        }
    }
    FrameOutcome::Reconnect
}
