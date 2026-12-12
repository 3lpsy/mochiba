//! Push SSE driver for live session and global egress traffic feeds.

use dioxus::prelude::*;
use gatehouse_webui_api::{
    Client, EGRESS_STREAM_EVENTS, EgressStreamItem, EventSourceStream, GlobalTrafficFilter,
    SseFrame, StreamFallback, global_network_traffic_stream_url, parse_egress_frame,
    session_network_stream_url,
};

use crate::state::TrafficRing;
use crate::view::EgressMonitorScope;

/// Live connection status displayed in the egress monitor header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MonitorConnection {
    Connecting,
    Live,
    Reconnecting(u32),
    Revoked,
}

impl MonitorConnection {
    pub fn label(self) -> String {
        match self {
            Self::Connecting => "Connecting".to_owned(),
            Self::Live => "Live".to_owned(),
            Self::Reconnecting(attempt) => format!("Reconnecting ({attempt})"),
            Self::Revoked => "Stream revoked".to_owned(),
        }
    }

    pub const fn css_class(self) -> &'static str {
        match self {
            Self::Connecting => "conn-connecting",
            Self::Live => "conn-live",
            Self::Reconnecting(_) => "conn-reconnecting",
            Self::Revoked => "conn-revoked",
        }
    }
}

/// Runs the reconnectable push SSE loop until unmounted or revoked.
pub async fn run_egress_stream(
    client: Client,
    scope: EgressMonitorScope,
    mut ring: Signal<TrafficRing>,
    mut connection: Signal<MonitorConnection>,
) {
    let mut fallback = StreamFallback::new();
    let mut attempt: u32 = 0;

    loop {
        client.await_hold().await;
        let cursor = ring.peek().last_event_id.clone();
        let url = match &scope {
            EgressMonitorScope::Session(session_id) => {
                session_network_stream_url(*session_id, cursor.as_deref())
            }
            EgressMonitorScope::Global => global_network_traffic_stream_url(&GlobalTrafficFilter {
                after_event_id: cursor,
                ..GlobalTrafficFilter::default()
            }),
        };

        let Ok(mut stream) = EventSourceStream::open(&url, EGRESS_STREAM_EVENTS) else {
            let delay_ms = fallback.on_error();
            attempt = attempt.saturating_add(1);
            connection.set(MonitorConnection::Reconnecting(attempt));
            gloo_timers::future::TimeoutFuture::new(delay_ms).await;
            continue;
        };

        let mut needs_reconnect = false;
        while let Some(frame) = stream.next_frame().await {
            match frame {
                SseFrame::Open => {
                    fallback.on_open();
                    attempt = 0;
                    connection.set(MonitorConnection::Live);
                }
                SseFrame::Event { name, data } => match parse_egress_frame(&name, &data) {
                    Ok(Some(EgressStreamItem::Traffic(event))) => {
                        ring.write().push_incoming(*event);
                    }
                    Ok(Some(EgressStreamItem::Resync)) => {
                        // Clear stale cursor so reconnect does not loop on cursor_reset.
                        ring.write().last_event_id = None;
                        needs_reconnect = true;
                        break;
                    }
                    Ok(Some(EgressStreamItem::Revoked)) => {
                        connection.set(MonitorConnection::Revoked);
                        return;
                    }
                    Ok(None) | Err(_) => {}
                },
                SseFrame::Error => {
                    needs_reconnect = true;
                    break;
                }
            }
        }
        stream.close();

        if !needs_reconnect {
            // Stream ended cleanly; reconnect with backoff using the last cursor.
            attempt = attempt.saturating_add(1);
            let delay_ms = fallback.on_error();
            connection.set(MonitorConnection::Reconnecting(attempt));
            gloo_timers::future::TimeoutFuture::new(delay_ms).await;
            continue;
        }
        let delay_ms = fallback.on_error();
        attempt = attempt.saturating_add(1);
        connection.set(MonitorConnection::Reconnecting(attempt));
        gloo_timers::future::TimeoutFuture::new(delay_ms).await;
    }
}
