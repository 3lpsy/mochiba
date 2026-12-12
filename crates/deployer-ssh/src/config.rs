use std::{fmt, path::PathBuf, sync::Arc};

use deployer::DeployError;
use serde::Deserialize;

use crate::runner::{SshRunner, TokioSshRunner};

const DEFAULT_PORT: u16 = 22;
const DEFAULT_CONNECT_TIMEOUT_SECS: u16 = 15;

const fn default_port() -> u16 {
    DEFAULT_PORT
}

const fn default_connect_timeout_secs() -> u16 {
    DEFAULT_CONNECT_TIMEOUT_SECS
}

/// Configuration for provisioning ephemeral Gatehouse orchestrators over SSH.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SshDeployConfig {
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    pub username: String,
    pub identity_file: PathBuf,
    pub known_hosts_file: PathBuf,
    pub remote_base_dir: PathBuf,
    pub remote_gatehouse_bin: PathBuf,
    #[serde(default)]
    pub ssh_bin: Option<PathBuf>,
    #[serde(default = "default_connect_timeout_secs")]
    pub connect_timeout_secs: u16,
    #[serde(default)]
    pub use_systemd_run: bool,
    #[serde(skip)]
    pub(crate) runner: Option<Arc<dyn SshRunner>>,
}

impl fmt::Debug for SshDeployConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SshDeployConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("identity_file", &self.identity_file)
            .field("known_hosts_file", &self.known_hosts_file)
            .field("remote_base_dir", &self.remote_base_dir)
            .field("remote_gatehouse_bin", &self.remote_gatehouse_bin)
            .field("ssh_bin", &self.ssh_bin)
            .field("connect_timeout_secs", &self.connect_timeout_secs)
            .field("use_systemd_run", &self.use_systemd_run)
            .finish_non_exhaustive()
    }
}

impl SshDeployConfig {
    /// Validate all host, identity, `known_hosts`, and remote path invariants.
    pub fn validate(&self) -> Result<(), DeployError> {
        crate::validate::validate_config(self)
    }

    pub(crate) fn ssh_binary(&self) -> PathBuf {
        self.ssh_bin.clone().unwrap_or_else(|| PathBuf::from("ssh"))
    }

    pub(crate) fn effective_runner(&self) -> Arc<dyn SshRunner> {
        self.runner
            .clone()
            .unwrap_or_else(|| Arc::new(TokioSshRunner))
    }

    #[cfg(test)]
    pub(crate) fn with_runner(mut self, runner: Arc<dyn SshRunner>) -> Self {
        self.runner = Some(runner);
        self
    }
}
