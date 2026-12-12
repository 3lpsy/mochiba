use std::time::Duration;

use orch_driver::DriverError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenCodeConfig {
    pub executable: String,
    pub startup_timeout: Duration,
    pub request_timeout: Duration,
    pub termination_grace: Duration,
    pub container_port: u16,
    pub max_sse_reconnects: u8,
}

impl OpenCodeConfig {
    pub fn new(executable: impl Into<String>) -> Self {
        Self {
            executable: executable.into(),
            ..Self::default()
        }
    }

    pub fn ensure_valid(&self) -> Result<(), DriverError> {
        if self.executable.trim().is_empty()
            || self.executable.len() > 4_096
            || self.executable.contains('\0')
        {
            return Err(DriverError::context(
                "opencode.executable",
                "must be a non-empty command name",
            ));
        }
        for (field, duration) in [
            ("opencode.startup_timeout", self.startup_timeout),
            ("opencode.request_timeout", self.request_timeout),
            ("opencode.termination_grace", self.termination_grace),
        ] {
            if duration.is_zero() || duration > Duration::from_mins(5) {
                return Err(DriverError::context(
                    field,
                    "must be between one nanosecond and five minutes",
                ));
            }
        }
        if self.container_port == 0 {
            return Err(DriverError::context(
                "opencode.container_port",
                "must be greater than zero",
            ));
        }
        if self.max_sse_reconnects == 0 {
            return Err(DriverError::context(
                "opencode.max_sse_reconnects",
                "must be greater than zero",
            ));
        }
        Ok(())
    }
}

impl Default for OpenCodeConfig {
    fn default() -> Self {
        Self {
            executable: "opencode".to_owned(),
            startup_timeout: Duration::from_secs(15),
            request_timeout: Duration::from_secs(15),
            termination_grace: Duration::from_secs(3),
            container_port: 4_096,
            max_sse_reconnects: 3,
        }
    }
}
