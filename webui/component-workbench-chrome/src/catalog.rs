use dioxus::prelude::*;
use futures_util::StreamExt as _;
use gatehouse_webui_api::{
    ApiError, CatalogStreamItem, Client, Document, EventSourceStream, Machine, SessionSummary,
    SseFrame, StreamFallback, catalog_stream_url, parse_catalog_frame, sse::CATALOG_STREAM_EVENTS,
};
use mochiba_webui_provider_workbench::polling::PollGate;
use std::collections::BTreeSet;

use crate::catalog_state::{CatalogAction, apply_catalog_item};

const FALLBACK_POLL_MS: u32 = 5_000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum RefreshOutcome {
    Ok,
    Unauthenticated,
    TransientError,
}

pub fn use_sessions(
    client: Client,
    on_reauthenticate: EventHandler<()>,
) -> (Signal<Vec<Document<SessionSummary>>>, Signal<String>) {
    let sessions = use_signal(Vec::<Document<SessionSummary>>::new);
    let error = use_signal(String::new);
    let gate = use_context::<PollGate>();
    use_future(move || {
        run_catalog_stream(client.clone(), gate, sessions, error, on_reauthenticate)
    });
    (sessions, error)
}

async fn run_catalog_stream(
    client: Client,
    gate: PollGate,
    sessions: Signal<Vec<Document<SessionSummary>>>,
    error: Signal<String>,
    on_reauthenticate: EventHandler<()>,
) {
    let mut fallback = StreamFallback::new();
    let mut consecutive_revocations = 0_u32;

    // Load the initial snapshot before opening live catalog SSE updates.
    loop {
        if refresh_catalog(&client, gate, sessions, error, on_reauthenticate).await
            == RefreshOutcome::Ok
        {
            break;
        }
        gloo_timers::future::TimeoutFuture::new(FALLBACK_POLL_MS).await;
    }

    loop {
        gate.wait(None).await;
        client.await_hold().await;

        let url = catalog_stream_url();
        match EventSourceStream::open(&url, CATALOG_STREAM_EVENTS) {
            Ok(stream) => {
                let (revoked, received_update) = consume_catalog_stream(
                    stream,
                    &client,
                    gate,
                    sessions,
                    error,
                    on_reauthenticate,
                    &mut fallback,
                )
                .await;
                if received_update {
                    consecutive_revocations = 0;
                }
                if revoked {
                    consecutive_revocations = consecutive_revocations.saturating_add(1);
                    let outcome =
                        refresh_catalog(&client, gate, sessions, error, on_reauthenticate).await;
                    gate.wait(None).await;
                    client.await_hold().await;
                    let can_reconnect_now = match outcome {
                        RefreshOutcome::Unauthenticated => {
                            let recovered =
                                refresh_catalog(&client, gate, sessions, error, on_reauthenticate)
                                    .await
                                    == RefreshOutcome::Ok;
                            if recovered {
                                consecutive_revocations = 0;
                            }
                            recovered
                        }
                        RefreshOutcome::Ok => consecutive_revocations == 1,
                        RefreshOutcome::TransientError => false,
                    };
                    if can_reconnect_now {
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

        while fallback.is_fallback() {
            gloo_timers::future::TimeoutFuture::new(FALLBACK_POLL_MS).await;
            let _ = refresh_catalog(&client, gate, sessions, error, on_reauthenticate).await;
            if fallback.is_retry_due(FALLBACK_POLL_MS) {
                fallback.begin_reconnect();
                break;
            }
        }
    }
}

async fn consume_catalog_stream(
    mut stream: EventSourceStream,
    client: &Client,
    gate: PollGate,
    mut sessions: Signal<Vec<Document<SessionSummary>>>,
    error: Signal<String>,
    on_reauthenticate: EventHandler<()>,
    fallback: &mut StreamFallback,
) -> (bool, bool) {
    let mut revoked = false;
    let mut received_update = false;
    while let Some(frame) = stream.next().await {
        match frame {
            SseFrame::Open => {
                fallback.on_open();
                clear_error(error);
                // Reconcile any session mutations that landed between REST fetch and SSE open.
                let _ = refresh_catalog(client, gate, sessions, error, on_reauthenticate).await;
            }
            SseFrame::Event { name, data } => match parse_catalog_frame(&name, &data) {
                Ok(Some(CatalogStreamItem::Resync)) | Err(_) => {
                    let _ = refresh_catalog(client, gate, sessions, error, on_reauthenticate).await;
                }
                Ok(Some(CatalogStreamItem::Revoked)) => {
                    stream.close();
                    revoked = true;
                    break;
                }
                Ok(Some(item)) => {
                    if apply_catalog_item(&mut sessions.write(), item) == CatalogAction::Updated {
                        received_update = true;
                        clear_error(error);
                    }
                }
                Ok(None) => {}
            },
            SseFrame::Error => break,
        }
    }
    drop(stream);
    (revoked, received_update)
}

async fn refresh_catalog(
    client: &Client,
    gate: PollGate,
    mut sessions: Signal<Vec<Document<SessionSummary>>>,
    mut error: Signal<String>,
    on_reauthenticate: EventHandler<()>,
) -> RefreshOutcome {
    gate.wait(None).await;
    client.await_hold().await;
    match client.catalog_all::<SessionSummary>("sessions").await {
        Ok(rows) => {
            if *sessions.peek() != rows {
                sessions.set(rows);
            }
            clear_error(error);
            RefreshOutcome::Ok
        }
        Err(ApiError::Unauthenticated) => {
            error.set("Sign in again to continue. Your draft is kept.".into());
            gate.failed(None, ApiError::Unauthenticated);
            on_reauthenticate.call(());
            RefreshOutcome::Unauthenticated
        }
        Err(failure) => {
            error.set(failure.to_string());
            RefreshOutcome::TransientError
        }
    }
}

fn clear_error(mut error: Signal<String>) {
    if !error.peek().is_empty() {
        error.set(String::new());
    }
}

/// Fetches machines once and refreshes only when sessions reference a new orchestrator ID.
pub fn use_machines(
    client: Client,
    sessions: Signal<Vec<Document<SessionSummary>>>,
) -> Resource<Result<Vec<Document<Machine>>, gatehouse_webui_api::ApiError>> {
    let machine_ids = use_memo(move || {
        sessions
            .read()
            .iter()
            .map(|row| row.value.machine_id.clone())
            .collect::<BTreeSet<_>>()
    });
    use_resource(move || {
        let _ = machine_ids();
        let client = client.clone();
        async move { client.catalog_all::<Machine>("machines").await }
    })
}
