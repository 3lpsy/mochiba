//! Dual-target HTTP API client for Gatehouse `/api/v1` endpoints.

mod body;
mod client;
mod error;
mod failure;
mod http;
mod networking;
mod request;
mod transport;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

pub use body::{BoundedBody, RESPONSE_LIMIT};
pub use client::ApiClient;
pub use error::ApiClientError;
pub use failure::ApiFailure;
pub use gatehouse_wire as wire;
pub use http::HttpTransport;
pub use request::{
    ApiBytesResponse, ApiRequest, ApiResponse, MAX_PATH_LEN, MAX_REQUEST_BODY_LEN, Method,
};
pub use transport::Transport;
