use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use deployer::DeployError;
use sha2::{Digest, Sha256};
use tokio::process::Command;
use tokio::time::timeout;
use uuid::Uuid;

use crate::config::FirecrackerConfig;

const IP_CMD_TIMEOUT: Duration = Duration::from_secs(10);

/// Deterministic TAP interface name (`<= 15` chars) and locally-administered unicast guest MAC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TapAllocation {
    pub(crate) host_dev_name: String,
    pub(crate) guest_mac: String,
}

/// Manages host Linux TAP devices via `ip tuntap` and `ip link`.
#[derive(Debug, Clone)]
pub(crate) struct TapManager {
    tap_prefix: String,
    bridge: Option<String>,
    owner: Option<(u32, u32)>,
    ip_helper_bin: PathBuf,
}

impl TapManager {
    pub(crate) fn from_config(config: &FirecrackerConfig) -> Self {
        Self {
            tap_prefix: config.network.tap_prefix.clone(),
            bridge: config.network.bridge.clone(),
            owner: config.jailer.as_ref().map(|j| (j.uid, j.gid)),
            ip_helper_bin: config.ip_helper_bin(),
        }
    }

    /// Derive a deterministic `<= 15`-char TAP name `<prefix><8-hex-sha256(id)>` and `02:...` MAC.
    pub(crate) fn derive(&self, id: Uuid) -> TapAllocation {
        let digest = Sha256::digest(id.as_bytes());
        let suffix = hex::encode(&digest[..4]);
        let host_dev_name = format!("{}{suffix}", self.tap_prefix);
        let guest_mac = format!(
            "02:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
            digest[4], digest[5], digest[6], digest[7], digest[8]
        );
        TapAllocation {
            host_dev_name,
            guest_mac,
        }
    }

    pub(crate) fn tuntap_add_args(&self, tap_name: &str) -> Vec<String> {
        let mut args = vec![
            "tuntap".to_owned(),
            "add".to_owned(),
            "dev".to_owned(),
            tap_name.to_owned(),
            "mode".to_owned(),
            "tap".to_owned(),
        ];
        if let Some((uid, gid)) = self.owner {
            args.push("user".to_owned());
            args.push(uid.to_string());
            args.push("group".to_owned());
            args.push(gid.to_string());
        }
        args
    }

    pub(crate) async fn allocate(&self, id: Uuid) -> Result<TapAllocation, DeployError> {
        let alloc = self.derive(id);
        let add_args = self.tuntap_add_args(&alloc.host_dev_name);
        self.run_ip(&add_args).await?;

        if let Some(bridge) = &self.bridge {
            let master_args = [
                "link",
                "set",
                "dev",
                alloc.host_dev_name.as_str(),
                "master",
                bridge.as_str(),
            ];
            if let Err(error) = self.run_ip(&master_args).await {
                let _ = self.release(&alloc.host_dev_name).await;
                return Err(error);
            }
        }

        let up_args = ["link", "set", "dev", alloc.host_dev_name.as_str(), "up"];
        if let Err(error) = self.run_ip(&up_args).await {
            let _ = self.release(&alloc.host_dev_name).await;
            return Err(error);
        }

        Ok(alloc)
    }

    /// Idempotently delete a host TAP interface, succeeding if it is already absent.
    pub(crate) async fn release(&self, tap_name: &str) -> Result<(), DeployError> {
        if tap_name.is_empty()
            || tap_name.len() > 15
            || !tap_name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return Err(DeployError::Invalid);
        }
        let output = timeout(
            IP_CMD_TIMEOUT,
            Command::new(&self.ip_helper_bin)
                .args(["link", "del", "dev", tap_name])
                .kill_on_drop(true)
                .stdin(Stdio::null())
                .output(),
        )
        .await
        .map_err(|_| DeployError::Unavailable)?
        .map_err(|_| DeployError::Unavailable)?;

        if output.status.success() {
            return Ok(());
        }
        let stderr = String::from_utf8_lossy(&output.stderr).to_ascii_lowercase();
        if stderr.contains("cannot find device") || stderr.contains("does not exist") {
            Ok(())
        } else {
            Err(DeployError::Unavailable)
        }
    }

    async fn run_ip<S: AsRef<str>>(&self, args: &[S]) -> Result<(), DeployError> {
        let output = timeout(
            IP_CMD_TIMEOUT,
            Command::new(&self.ip_helper_bin)
                .args(args.iter().map(AsRef::as_ref))
                .kill_on_drop(true)
                .stdin(Stdio::null())
                .output(),
        )
        .await
        .map_err(|_| DeployError::Unavailable)?
        .map_err(|_| DeployError::Unavailable)?;
        if output.status.success() {
            Ok(())
        } else {
            Err(DeployError::Unavailable)
        }
    }
}
