use std::path::PathBuf;

use async_trait::async_trait;
use bytes::Bytes;

use crate::launch::{ensure_absolute, ensure_identity};
use crate::{ProcessSignal, RuntimeError, RuntimeIdentity, RuntimeProcessId};

/// Validated specification for opening an interactive PTY inside a running session runtime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PtySpec {
    pub process_id: RuntimeProcessId,
    pub working_directory: PathBuf,
    pub home_directory: PathBuf,
    pub identity: RuntimeIdentity,
    pub columns: u16,
    pub rows: u16,
    pub command: Option<Vec<String>>,
}

impl PtySpec {
    pub fn ensure_valid(&self) -> Result<(), RuntimeError> {
        if self.columns == 0 || self.columns > 500 || self.rows == 0 || self.rows > 500 {
            return Err(RuntimeError::invalid(
                "pty.size",
                "columns and rows must be between 1 and 500",
            ));
        }
        ensure_absolute(&self.working_directory, "pty.working_directory")?;
        ensure_absolute(&self.home_directory, "pty.home_directory")?;
        ensure_identity(&self.identity)?;
        if let Some(command) = &self.command {
            if command.is_empty() || command.len() > 64 {
                return Err(RuntimeError::invalid(
                    "pty.command",
                    "command must contain between 1 and 64 arguments",
                ));
            }
            if command[0].trim().is_empty() {
                return Err(RuntimeError::invalid(
                    "pty.command",
                    "executable must not be empty",
                ));
            }
            for arg in command {
                if arg.len() > 4_096 || arg.contains('\0') {
                    return Err(RuntimeError::invalid(
                        "pty.command",
                        "argument has an invalid encoded value",
                    ));
                }
            }
        }
        Ok(())
    }
}

/// Interactive pseudo-terminal stream delegated to a runtime backend.
#[async_trait]
pub trait PtySession: Send + Sync {
    async fn read(&self) -> Result<Option<Bytes>, RuntimeError>;
    async fn write(&self, data: &[u8]) -> Result<(), RuntimeError>;
    async fn resize(&self, columns: u16, rows: u16) -> Result<(), RuntimeError>;
    async fn signal(&self, signal: ProcessSignal) -> Result<(), RuntimeError>;
    async fn close(&self) -> Result<(), RuntimeError>;
}
