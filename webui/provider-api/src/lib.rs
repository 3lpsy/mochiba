//! Dioxus API context provider and browser transport with structured failure reporting.

// Dioxus components use PascalCase function names.
#![allow(non_snake_case)]

mod context;
mod provider;
mod transport;

#[cfg(test)]
mod tests;

pub use context::{ApiContext, WebApiClient};
pub use mochiba_apiclient::{ApiClientError, ApiFailure, Method, wire};
pub use provider::{ApiProvider, use_api};
pub use transport::WebTransport;
