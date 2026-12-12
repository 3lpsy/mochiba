use std::time::Duration;

use orch_driver::DriverError;

pub const DEFAULT_MAX_LINE_BYTES: usize = 1_048_576;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeDriverConfig {
    pub executable: String,
    pub max_line_bytes: usize,
    pub termination_grace: Duration,
}

impl ClaudeDriverConfig {
    pub fn ensure_valid(&self) -> Result<(), DriverError> {
        if self.executable.trim().is_empty()
            || self.executable.len() > 4_096
            || self.executable.contains('\0')
        {
            return Err(DriverError::context(
                "claude.executable",
                "must be a non-empty command name",
            ));
        }
        if !(1_024..=16_777_216).contains(&self.max_line_bytes) {
            return Err(DriverError::context(
                "claude.max_line_bytes",
                "must be between 1024 and 16777216",
            ));
        }
        if self.termination_grace.is_zero() || self.termination_grace > Duration::from_mins(1) {
            return Err(DriverError::context(
                "claude.termination_grace",
                "must be greater than zero and at most 60 seconds",
            ));
        }
        Ok(())
    }
}

impl Default for ClaudeDriverConfig {
    fn default() -> Self {
        Self {
            executable: "claude".to_owned(),
            max_line_bytes: DEFAULT_MAX_LINE_BYTES,
            termination_grace: Duration::from_secs(5),
        }
    }
}
