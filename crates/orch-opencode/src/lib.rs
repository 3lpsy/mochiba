//! Supervised `OpenCode` HTTP and SSE harness driver.

mod auth;
mod config;
mod driver;
mod error;
mod http;
mod session;

pub use config::OpenCodeConfig;
pub use driver::OpenCodeDriver;

#[cfg(test)]
mod tests;
