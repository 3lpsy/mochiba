use super::server::Shared;
use crate::common::{describe, halves, is_stop_request, text_parts};
use axum::{
    body::{Body, Bytes},
    http::{StatusCode, header},
    response::Response,
};
use serde_json::{Value, json};
use std::{fmt::Write, time::Duration};
use tokio::sync::mpsc;

// Like OpenCode, prompt_async acknowledges first and streams the turn as events afterwards.
pub(super) fn prompt(server: &Shared, body: &Value) -> Response {
    let turn = {
        let mut state = server.lock();
        state.turn += 1;
        state.is_busy = true;
        state.turn
    };
    let text = text_parts(&body["parts"]);
    let server = server.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(20)).await;
        let (message, part) = (format!("msg_{turn}"), format!("prt_{turn}"));
        server.publish("session.status", json!({"status": {"type": "busy"}}));
        server.publish("message.part.updated", json!({"part": {"id": part, "type": "text", "sessionID": server.session, "messageID": message, "text": ""}}));
        let held = is_stop_request(&text);
        let reply = if held {
            "Waiting for cancellation.".to_owned()
        } else {
            describe("OpenCode", turn, &text)
        };
        for delta in halves(&reply) {
            server.publish(
                "message.part.delta",
                json!({"messageID": message, "partID": part, "field": "text", "delta": delta}),
            );
        }
        if !held {
            server.lock().is_busy = false;
            server.publish("session.idle", json!({}));
        }
    });
    Response::builder()
        .status(StatusCode::NO_CONTENT)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::empty())
        .unwrap_or_default()
}

// Each subscriber sees events published after it connected, or a heartbeat every second.
pub(super) fn events(server: Shared) -> Response {
    let (sender, receiver) =
        mpsc::channel::<std::result::Result<Bytes, std::convert::Infallible>>(16);
    let mut cursor = server.lock().events.len();
    tokio::spawn(async move {
        loop {
            let published = server.published.notified();
            tokio::pin!(published);
            published.as_mut().enable();
            if server.lock().events.len() == cursor {
                let _ = tokio::time::timeout(Duration::from_secs(1), published).await;
            }
            let batch: String = {
                let state = server.lock();
                let batch =
                    state.events[cursor..]
                        .iter()
                        .fold(String::new(), |mut batch, event| {
                            let _ = write!(batch, "data: {event}\n\n");
                            batch
                        });
                cursor = state.events.len();
                batch
            };
            let chunk = if batch.is_empty() {
                ": heartbeat\n\n".to_owned()
            } else {
                batch
            };
            if sender.send(Ok(Bytes::from(chunk))).await.is_err() {
                return;
            }
        }
    });
    Response::builder()
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache")
        .body(Body::from_stream(
            tokio_stream::wrappers::ReceiverStream::new(receiver),
        ))
        .unwrap_or_default()
}
