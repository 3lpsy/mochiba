use std::cell::RefCell;
use std::rc::Rc;

use dioxus::prelude::*;
use futures_util::StreamExt as _;
use futures_util::future::Either;
use gatehouse_webui_api::{
    Client, EventSourceStream, SseFrame, StreamFallback, sse::TERMINAL_STREAM_EVENTS,
    terminal_stream_url,
};
use gatehouse_wire::{RequestId, SessionId};

use super::fallback::{FallbackOutcome, drive_fallback_poll};
use super::frames::{FrameOutcome, handle_sse_event};
use super::io::{
    SessionCursor, TerminalSignals, apply_page_to_signals, flush_io, open_or_restore, pause,
};

const RESIZE_CHECK_MS: u32 = 800;

enum LiveOutcome {
    Closed,
    Reconnect,
    YieldStream,
    Fallback,
}

/// Runs terminal open/restore, SSE live output streaming, REST mutations, and fallback polling.
pub(crate) async fn run_terminal_stream(
    client: Client,
    session: SessionId,
    terminal_id: RequestId,
    is_restored: bool,
    parser: Rc<RefCell<vt100::Parser>>,
    input_ready: UseWaker<()>,
    mut signals: TerminalSignals,
) {
    let Some(first_page) =
        open_or_restore(&client, session, terminal_id, is_restored, &mut signals).await
    else {
        signals.connected.set(false);
        return;
    };

    let mut cursor = SessionCursor {
        after: 0,
        size: (80, 14),
        can_resize: false,
        has_gap: false,
    };
    if let Some(page) = first_page
        && apply_page_to_signals(&page, &mut cursor, &parser, &mut signals, false)
    {
        signals.connected.set(false);
        return;
    }

    let mut fallback = StreamFallback::new();
    let mut delay_ms = 80_u32;

    loop {
        if let Err((err, uncertain)) = flush_io(
            &client,
            session,
            terminal_id,
            &mut cursor,
            &parser,
            &mut signals,
        )
        .await
        {
            if !pause(err, &mut signals, uncertain).await {
                break;
            }
            fallback.reset();
            continue;
        }
        if !signals.pending.peek().is_empty() {
            continue;
        }

        client.await_hold().await;
        if *signals.live_stream.peek() {
            let url = terminal_stream_url(session, terminal_id, cursor.after);
            match EventSourceStream::open(&url, TERMINAL_STREAM_EVENTS) {
                Ok(stream) => {
                    match drive_live_stream(
                        stream,
                        &client,
                        session,
                        terminal_id,
                        &mut cursor,
                        &parser,
                        input_ready,
                        &mut signals,
                        &mut fallback,
                    )
                    .await
                    {
                        LiveOutcome::Closed => break,
                        LiveOutcome::Reconnect => continue,
                        LiveOutcome::YieldStream => {}
                        LiveOutcome::Fallback => {
                            let _ = fallback.on_error();
                        }
                    }
                }
                Err(_) => {
                    fallback.on_error();
                }
            }
        }

        match drive_fallback_poll(
            &client,
            session,
            terminal_id,
            &mut cursor,
            &parser,
            input_ready,
            &mut signals,
            &mut fallback,
            &mut delay_ms,
        )
        .await
        {
            FallbackOutcome::Closed => break,
            FallbackOutcome::Reconnect => {}
        }
    }

    signals.connected.set(false);
}

#[allow(clippy::too_many_arguments)]
async fn drive_live_stream(
    mut stream: EventSourceStream,
    client: &Client,
    session: SessionId,
    terminal_id: RequestId,
    cursor: &mut SessionCursor,
    parser: &Rc<RefCell<vt100::Parser>>,
    input_ready: UseWaker<()>,
    signals: &mut TerminalSignals,
    fallback: &mut StreamFallback,
) -> LiveOutcome {
    let mut revoked = false;
    loop {
        if !*signals.live_stream.peek() {
            stream.close();
            drop(stream);
            return LiveOutcome::YieldStream;
        }
        if let Err((err, uncertain)) =
            flush_io(client, session, terminal_id, cursor, parser, signals).await
        {
            stream.close();
            drop(stream);
            if !pause(err, signals, uncertain).await {
                return LiveOutcome::Closed;
            }
            fallback.reset();
            return LiveOutcome::Reconnect;
        }
        if !signals.pending.peek().is_empty() {
            continue;
        }

        let wake_result = await_live_wake(&mut stream, input_ready, cursor.can_resize).await;
        match wake_result {
            LiveWake::IoOrResize => {}
            LiveWake::Frame(Some(SseFrame::Open)) => fallback.on_open(),
            LiveWake::Frame(Some(SseFrame::Event { name, data })) => {
                match handle_sse_event(
                    client,
                    session,
                    terminal_id,
                    &name,
                    &data,
                    cursor,
                    parser,
                    signals,
                )
                .await
                {
                    FrameOutcome::Continue => {}
                    FrameOutcome::Reconnect | FrameOutcome::Paused => {
                        stream.close();
                        drop(stream);
                        fallback.reset();
                        return LiveOutcome::Reconnect;
                    }
                    FrameOutcome::Closed => {
                        stream.close();
                        drop(stream);
                        return LiveOutcome::Closed;
                    }
                    FrameOutcome::Revoked => {
                        stream.close();
                        revoked = true;
                        break;
                    }
                }
            }
            LiveWake::Frame(Some(SseFrame::Error) | None) => break,
        }
    }
    drop(stream);

    if revoked {
        match client
            .terminal_output(session, terminal_id, cursor.after)
            .await
        {
            Ok(page) => {
                if apply_page_to_signals(&page, cursor, parser, signals, false) {
                    return LiveOutcome::Closed;
                }
                return LiveOutcome::Fallback;
            }
            Err(err) => {
                if !pause(err, signals, false).await {
                    return LiveOutcome::Closed;
                }
                fallback.reset();
                return LiveOutcome::Reconnect;
            }
        }
    }
    LiveOutcome::Fallback
}

enum LiveWake {
    Frame(Option<SseFrame>),
    IoOrResize,
}

async fn await_live_wake(
    stream: &mut EventSourceStream,
    input_ready: UseWaker<()>,
    can_resize: bool,
) -> LiveWake {
    let next_frame = stream.next();
    let next_input = std::pin::pin!(input_ready.wait());
    if can_resize {
        let resize_tick = gloo_timers::future::TimeoutFuture::new(RESIZE_CHECK_MS);
        let io_or_resize = futures_util::future::select(next_input, resize_tick);
        match futures_util::future::select(next_frame, io_or_resize).await {
            Either::Left((frame, _)) => LiveWake::Frame(frame),
            Either::Right((_, _)) => LiveWake::IoOrResize,
        }
    } else {
        match futures_util::future::select(next_frame, next_input).await {
            Either::Left((frame, _)) => LiveWake::Frame(frame),
            Either::Right((_, _)) => LiveWake::IoOrResize,
        }
    }
}
