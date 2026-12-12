//! Reusable browser Server-Sent Events client, wire parsers, and fallback state machine.

#[cfg(target_arch = "wasm32")]
mod browser;
mod egress;
mod fallback;
#[cfg(not(target_arch = "wasm32"))]
mod stub;
#[cfg(test)]
mod tests;
mod types;

#[cfg(target_arch = "wasm32")]
pub use browser::EventSourceStream;
pub use egress::{
    EGRESS_STREAM_EVENTS, EgressStreamItem, global_network_traffic_stream_url, parse_egress_frame,
    session_network_stream_url,
};
pub use fallback::{StreamFallback, StreamMode, backoff_ms};
#[cfg(not(target_arch = "wasm32"))]
pub use stub::EventSourceStream;
pub use types::{
    CATALOG_STREAM_EVENTS, CatalogStreamItem, SESSION_STREAM_EVENTS, SessionStreamItem, SseFrame,
    TERMINAL_STREAM_EVENTS, TerminalStreamItem, catalog_stream_url, parse_catalog_frame,
    parse_session_frame, parse_terminal_frame, session_stream_url, terminal_stream_url,
};
