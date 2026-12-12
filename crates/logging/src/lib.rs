//! Process logging shared by Gatehouse and orchestrator entrypoints.
mod config;
mod error;
mod json;
mod slow;
mod subscriber;

pub use config::{Config, Console};
pub use error::Error;
pub use slow::{SlowThresholds, slow_request_threshold};
pub use subscriber::{init, subscriber};

#[cfg(test)]
mod tests;
