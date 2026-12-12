use std::collections::BTreeMap;
use std::time::Duration;

use gatehouse_wire::{MAX_ACP_AGENTS, is_valid_acp_agent_id};
use orch_driver::DriverError;

pub const MAX_ACP_STATIC_ARGS: usize = 64;
pub const MIN_ACP_STARTUP_TIMEOUT_MS: u64 = 1_000;
pub const MAX_ACP_STARTUP_TIMEOUT_MS: u64 = 300_000;

/// Immutable operator-configured ACP v1 CLI agent registered on an orchestrator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpAgentSpec {
    pub id: String,
    pub label: String,
    pub executable: String,
    pub args: Vec<String>,
    pub startup_timeout: Duration,
    pub add_dir_flag: Option<String>,
}

impl AcpAgentSpec {
    pub fn ensure_valid(&self) -> Result<(), DriverError> {
        if !is_valid_acp_agent_id(&self.id) {
            return Err(DriverError::context("acp.id", "invalid ACP agent slug"));
        }
        if self.label.trim().is_empty()
            || self.label.len() > 128
            || self.label.chars().any(char::is_control)
        {
            return Err(DriverError::context("acp.label", "invalid ACP agent label"));
        }
        if self.executable.trim().is_empty()
            || self.executable.len() > 4_096
            || self.executable.chars().any(char::is_control)
        {
            return Err(DriverError::context(
                "acp.executable",
                "invalid ACP executable",
            ));
        }
        if self.args.len() > MAX_ACP_STATIC_ARGS
            || self
                .args
                .iter()
                .any(|arg| arg.len() > 1_024 || arg.chars().any(char::is_control))
        {
            return Err(DriverError::context(
                "acp.args",
                "invalid or excessive static ACP arguments",
            ));
        }
        let ms = u64::try_from(self.startup_timeout.as_millis()).unwrap_or(u64::MAX);
        if !(MIN_ACP_STARTUP_TIMEOUT_MS..=MAX_ACP_STARTUP_TIMEOUT_MS).contains(&ms) {
            return Err(DriverError::context(
                "acp.startup_timeout",
                "must be between 1s and 300s",
            ));
        }
        if let Some(flag) = &self.add_dir_flag
            && (flag.trim().is_empty()
                || flag.len() > 64
                || flag.chars().any(|c| c.is_control() || c.is_whitespace()))
        {
            return Err(DriverError::context(
                "acp.add_dir_flag",
                "invalid add_dir_flag",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpDriverConfig {
    pub agents: BTreeMap<String, AcpAgentSpec>,
    pub termination_grace: Duration,
}

impl AcpDriverConfig {
    pub fn ensure_valid(&self) -> Result<(), DriverError> {
        if self.agents.len() > MAX_ACP_AGENTS {
            return Err(DriverError::context(
                "acp.agents",
                "too many ACP agents configured",
            ));
        }
        if self.termination_grace.is_zero() || self.termination_grace > Duration::from_secs(300) {
            return Err(DriverError::context(
                "acp.termination_grace",
                "must be between 1ns and 5 minutes",
            ));
        }
        for (key, spec) in &self.agents {
            if key != &spec.id {
                return Err(DriverError::context(
                    "acp.agents",
                    "agent map key must match spec.id",
                ));
            }
            spec.ensure_valid()?;
        }
        Ok(())
    }
}
