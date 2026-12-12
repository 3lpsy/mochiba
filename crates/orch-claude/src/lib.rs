//! Claude Code stream-json harness driver.

mod config;
mod driver;
mod launch;
mod probe;
mod session;
mod version;

pub use config::ClaudeDriverConfig;
pub use driver::ClaudeDriver;

#[cfg(test)]
mod tests;
