//! Sanitized local-process execution backend.

mod backend;
mod config;
mod platform;
mod process;
mod reconcile;

pub use backend::LocalBackend;
pub use config::LocalBackendConfig;

#[cfg(test)]
mod tests;
