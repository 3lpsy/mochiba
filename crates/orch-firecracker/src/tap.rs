use std::time::Duration;

use async_trait::async_trait;
use orch_runtime::RuntimeError;
use sha2::{Digest, Sha256};
use tokio::process::Command;
use tokio::time::timeout;

const IP_CMD_TIMEOUT: Duration = Duration::from_secs(10);

/// Host TAP device and deterministic guest MAC allocated for one microVM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TapAllocation {
    pub iface_id: String,
    pub host_dev_name: String,
    pub guest_mac: String,
}

/// Manages host TAP interface lifecycle for Firecracker microVMs.
#[async_trait]
pub trait TapManager: Send + Sync {
    async fn allocate(&self, vm_id: &str) -> Result<TapAllocation, RuntimeError>;
    async fn release(&self, host_dev_name: &str) -> Result<(), RuntimeError>;
}

/// Provisions and tears down Linux TAP interfaces via `ip tuntap` / `ip link`.
#[derive(Debug, Clone)]
pub struct SystemTapManager {
    tap_prefix: String,
    ip_helper_bin: String,
    owner: Option<(u32, u32)>,
}

impl SystemTapManager {
    pub fn new(tap_prefix: impl Into<String>, ip_helper_bin: impl Into<String>) -> Self {
        Self {
            tap_prefix: tap_prefix.into(),
            ip_helper_bin: ip_helper_bin.into(),
            owner: None,
        }
    }

    #[must_use]
    pub fn with_owner(mut self, uid: u32, gid: u32) -> Self {
        self.owner = Some((uid, gid));
        self
    }

    /// Derive a Linux-safe TAP name (`<= 15` chars) and locally-administered unicast MAC.
    pub fn derive_allocation(&self, vm_id: &str) -> TapAllocation {
        let digest = Sha256::digest(vm_id.as_bytes());
        let suffix = hex::encode(&digest[..4]);
        let host_dev_name = format!("{}{suffix}", self.tap_prefix);
        let guest_mac = format!(
            "02:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
            digest[4], digest[5], digest[6], digest[7], digest[8]
        );
        TapAllocation {
            iface_id: "eth0".to_owned(),
            host_dev_name,
            guest_mac,
        }
    }

    pub(crate) fn tuntap_add_args(&self, host_dev_name: &str) -> Vec<String> {
        let mut args = vec![
            "tuntap".to_owned(),
            "add".to_owned(),
            "dev".to_owned(),
            host_dev_name.to_owned(),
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
}

#[async_trait]
impl TapManager for SystemTapManager {
    async fn allocate(&self, vm_id: &str) -> Result<TapAllocation, RuntimeError> {
        let allocation = self.derive_allocation(vm_id);
        let add_args = self.tuntap_add_args(&allocation.host_dev_name);
        let add = timeout(
            IP_CMD_TIMEOUT,
            Command::new(&self.ip_helper_bin)
                .args(&add_args)
                .kill_on_drop(true)
                .output(),
        )
        .await
        .map_err(|_| RuntimeError::Timeout("create Firecracker TAP interface"))?
        .map_err(|error| RuntimeError::io("create Firecracker TAP interface", error))?;
        if !add.status.success() {
            return Err(RuntimeError::Backend(
                "ip tuntap add rejected TAP interface creation".to_owned(),
            ));
        }
        let up = timeout(
            IP_CMD_TIMEOUT,
            Command::new(&self.ip_helper_bin)
                .args(["link", "set", "dev", &allocation.host_dev_name, "up"])
                .kill_on_drop(true)
                .output(),
        )
        .await;
        match up {
            Ok(Ok(output)) if output.status.success() => Ok(allocation),
            Ok(Ok(_)) => {
                let _ = self.release(&allocation.host_dev_name).await;
                Err(RuntimeError::Backend(
                    "ip link set up rejected TAP interface activation".to_owned(),
                ))
            }
            Ok(Err(error)) => {
                let _ = self.release(&allocation.host_dev_name).await;
                Err(RuntimeError::io(
                    "bring up Firecracker TAP interface",
                    error,
                ))
            }
            Err(_) => {
                let _ = self.release(&allocation.host_dev_name).await;
                Err(RuntimeError::Timeout("bring up Firecracker TAP interface"))
            }
        }
    }

    async fn release(&self, host_dev_name: &str) -> Result<(), RuntimeError> {
        let valid = !host_dev_name.is_empty()
            && host_dev_name.len() <= 15
            && host_dev_name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
        if !valid {
            return Err(RuntimeError::invalid(
                "tap.host_dev_name",
                "invalid Linux interface name",
            ));
        }
        let output = timeout(
            IP_CMD_TIMEOUT,
            Command::new(&self.ip_helper_bin)
                .args(["link", "del", "dev", host_dev_name])
                .kill_on_drop(true)
                .output(),
        )
        .await
        .map_err(|_| RuntimeError::Timeout("delete Firecracker TAP interface"))?
        .map_err(|error| RuntimeError::io("delete Firecracker TAP interface", error))?;
        if output.status.success() {
            return Ok(());
        }
        let stderr = String::from_utf8_lossy(&output.stderr).to_ascii_lowercase();
        if stderr.contains("cannot find device") || stderr.contains("does not exist") {
            Ok(())
        } else {
            Err(RuntimeError::Backend(
                "ip link del failed to remove TAP interface".to_owned(),
            ))
        }
    }
}
