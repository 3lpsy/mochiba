use std::cell::RefCell;
use std::rc::Rc;

use dioxus::prelude::*;
use gatehouse_webui_api::{Client, StreamFallback};
use gatehouse_wire::{RequestId, SessionId};

use super::io::{SessionCursor, TerminalSignals, apply_page_to_signals, flush_io, pause};

pub(super) enum FallbackOutcome {
    Closed,
    Reconnect,
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn drive_fallback_poll(
    client: &Client,
    session: SessionId,
    terminal_id: RequestId,
    cursor: &mut SessionCursor,
    parser: &Rc<RefCell<vt100::Parser>>,
    input_ready: UseWaker<()>,
    signals: &mut TerminalSignals,
    fallback: &mut StreamFallback,
    delay_ms: &mut u32,
) -> FallbackOutcome {
    while fallback.is_fallback() || !*signals.live_stream.peek() {
        let (is_resized, is_typing) =
            match flush_io(client, session, terminal_id, cursor, parser, signals).await {
                Ok(flags) => flags,
                Err((err, uncertain)) => {
                    if !pause(err, signals, uncertain).await {
                        return FallbackOutcome::Closed;
                    }
                    fallback.reset();
                    return FallbackOutcome::Reconnect;
                }
            };
        match client
            .terminal_output(session, terminal_id, cursor.after)
            .await
        {
            Ok(page) => {
                let has_output = !page.chunks.is_empty();
                if apply_page_to_signals(&page, cursor, parser, signals, is_resized) {
                    return FallbackOutcome::Closed;
                }
                if !signals.pending.peek().is_empty() || (!page.is_running && has_output) {
                    continue;
                }
                let has_dims =
                    cursor.can_resize && crate::sizing::dimensions(terminal_id).is_some();
                *delay_ms = if has_output || is_typing {
                    80
                } else {
                    (*delay_ms * 2).min(if has_dims { 800 } else { 3_000 })
                };
            }
            Err(err) => {
                if !pause(err, signals, false).await {
                    return FallbackOutcome::Closed;
                }
                fallback.reset();
                return FallbackOutcome::Reconnect;
            }
        }
        let _ = futures_util::future::select(
            gloo_timers::future::TimeoutFuture::new(*delay_ms),
            std::pin::pin!(input_ready.wait()),
        )
        .await;
        if *signals.live_stream.peek() {
            if !fallback.is_fallback() {
                break;
            }
            if fallback.is_retry_due(*delay_ms) {
                fallback.begin_reconnect();
                break;
            }
        }
    }
    FallbackOutcome::Reconnect
}
