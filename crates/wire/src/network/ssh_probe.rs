use serde::{Deserialize, Serialize};

use super::validation::is_host_or_ip;
use crate::validation::ValidationBuilder;
use crate::{EnsureValid, ValidationErrors};

/// Admin-only request to TOFU-probe an SSH server's public host key and SHA-256 fingerprint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SshHostKeyProbeRequest {
    pub host: String,
    pub port: u16,
}

/// Verified public host key returned by an SSH-2 TOFU probe for pinning in `known_hosts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SshHostKeyProbeResult {
    pub host: String,
    pub port: u16,
    pub key_type: String,
    pub fingerprint_sha256: String,
    pub known_hosts_line: String,
}

impl EnsureValid for SshHostKeyProbeRequest {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut v = ValidationBuilder::default();
        v.require(
            is_host_or_ip(&self.host),
            "host",
            "invalid",
            "requires an IP or canonical lowercase DNS hostname",
        );
        v.require(self.port > 0, "port", "invalid", "must be positive");
        v.finish()
    }
}
