//! Orchestrator logging uses `ORCH_LOG`, `ORCH_LOG_FORMAT` and optional `ORCH_LOG_FILE`.
mod init;

pub use gatehouse_logging::{Config, Console, Error};
pub use init::init;
