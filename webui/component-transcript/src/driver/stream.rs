use dioxus::prelude::*;
use futures_util::StreamExt as _;
use gatehouse_webui_api::{
    ApiError, Client, EventSourceStream, SseFrame, StreamFallback, parse_session_frame,
    session_stream_url, sse::SESSION_STREAM_EVENTS,
};
use gatehouse_webui_model::EventTimeline;
use gatehouse_wire::SessionId;
use mochiba_webui_provider_workbench::polling::PollGate;

use super::hydrate::{apply_delta, clear_error, hydrate_session};
use crate::delta::{DeltaOutcome, MessageStore};

const FALLBACK_POLL_MS: u32 = 2_000;

/// Hydrates session events/messages over REST, then streams incremental SSE deltas with fallback.
pub(crate) async fn run_transcript_stream(
    client: Client,
    gate: PollGate,
    session: SessionId,
    timeline: Signal<EventTimeline>,
    messages: Signal<MessageStore>,
    mut error: Signal<String>,
    startup_failure: Signal<Option<String>>,
) {
    let mut fallback = StreamFallback::new();
    let mut consecutive_revocations = 0_u32;

    // Complete initial multi-page hydration before opening the live SSE cursor.
    loop {
        match hydrate_session(
            &client,
            gate,
            session,
            timeline,
            messages,
            error,
            startup_failure,
        )
        .await
        {
            Ok(()) => break,
            Err(err) => {
                error.set(err.to_string());
                gate.failed(Some(session), err);
                gloo_timers::future::TimeoutFuture::new(FALLBACK_POLL_MS).await;
            }
        }
    }

    loop {
        gate.wait(Some(session)).await;
        client.await_hold().await;

        let url = session_stream_url(session, timeline.peek().after(), messages.peek().after());
        match EventSourceStream::open(&url, SESSION_STREAM_EVENTS) {
            Ok(stream) => {
                let (revoked, received_event) = consume_live_stream(
                    stream,
                    &client,
                    gate,
                    session,
                    timeline,
                    messages,
                    error,
                    startup_failure,
                    &mut fallback,
                )
                .await;
                if received_event {
                    consecutive_revocations = 0;
                }
                if revoked {
                    consecutive_revocations = consecutive_revocations.saturating_add(1);
                    let rest_result = client.session(session).await;
                    let was_auth_hold = matches!(rest_result, Err(ApiError::Unauthenticated));
                    let rest_ok = rest_result.is_ok();
                    if let Err(err) = rest_result {
                        error.set(err.to_string());
                        gate.failed(Some(session), err);
                    }
                    gate.wait(Some(session)).await;
                    client.await_hold().await;
                    let can_reconnect_now =
                        was_auth_hold || (rest_ok && consecutive_revocations == 1);
                    if can_reconnect_now
                        && hydrate_session(
                            &client,
                            gate,
                            session,
                            timeline,
                            messages,
                            error,
                            startup_failure,
                        )
                        .await
                        .is_ok()
                    {
                        if was_auth_hold {
                            consecutive_revocations = 0;
                        }
                        fallback.reset();
                        continue;
                    }
                    fallback.on_error();
                } else {
                    fallback.on_error();
                }
            }
            Err(_) => {
                fallback.on_error();
            }
        }

        poll_fallback(
            &client,
            gate,
            session,
            timeline,
            messages,
            error,
            startup_failure,
            &mut fallback,
        )
        .await;
    }
}

#[allow(clippy::too_many_arguments)]
async fn consume_live_stream(
    mut stream: EventSourceStream,
    client: &Client,
    gate: PollGate,
    session: SessionId,
    timeline: Signal<EventTimeline>,
    messages: Signal<MessageStore>,
    mut error: Signal<String>,
    startup_failure: Signal<Option<String>>,
    fallback: &mut StreamFallback,
) -> (bool, bool) {
    let mut revoked = false;
    let mut received_event = false;
    while let Some(frame) = stream.next().await {
        match frame {
            SseFrame::Open => {
                fallback.on_open();
                clear_error(error);
            }
            SseFrame::Event { name, data } => match parse_session_frame(&name, &data) {
                Ok(Some(item)) => match apply_delta(timeline, messages, startup_failure, item) {
                    DeltaOutcome::Applied => {
                        received_event = true;
                        clear_error(error);
                    }
                    DeltaOutcome::NeedsCatchup => {
                        if let Err(err) = hydrate_session(
                            client,
                            gate,
                            session,
                            timeline,
                            messages,
                            error,
                            startup_failure,
                        )
                        .await
                        {
                            error.set(err.to_string());
                            gate.failed(Some(session), err);
                            stream.close();
                            break;
                        }
                    }
                    DeltaOutcome::Revoked => {
                        stream.close();
                        revoked = true;
                        break;
                    }
                    DeltaOutcome::Error(msg) => error.set(msg),
                },
                Ok(None) => {}
                Err(_) => {
                    let _ = hydrate_session(
                        client,
                        gate,
                        session,
                        timeline,
                        messages,
                        error,
                        startup_failure,
                    )
                    .await;
                }
            },
            SseFrame::Error => break,
        }
    }
    drop(stream);
    (revoked, received_event)
}

#[allow(clippy::too_many_arguments)]
async fn poll_fallback(
    client: &Client,
    gate: PollGate,
    session: SessionId,
    timeline: Signal<EventTimeline>,
    messages: Signal<MessageStore>,
    mut error: Signal<String>,
    startup_failure: Signal<Option<String>>,
    fallback: &mut StreamFallback,
) {
    while fallback.is_fallback() {
        gloo_timers::future::TimeoutFuture::new(FALLBACK_POLL_MS).await;
        gate.wait(Some(session)).await;
        client.await_hold().await;
        match hydrate_session(
            client,
            gate,
            session,
            timeline,
            messages,
            error,
            startup_failure,
        )
        .await
        {
            Ok(()) => clear_error(error),
            Err(err) => {
                error.set(err.to_string());
                gate.failed(Some(session), err);
            }
        }
        if fallback.is_retry_due(FALLBACK_POLL_MS) {
            fallback.begin_reconnect();
            break;
        }
    }
}
