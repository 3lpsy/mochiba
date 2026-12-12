use std::fmt::Write as _;
use std::net::Ipv4Addr;
use std::path::{Component, Path};

use deployer::DeployError;

use super::types::{DEFAULT_BOOT_ARGS, FirecrackerConfig, ParsedSubnet};

const MIN_ROOTFS_SIZE_MIB: u32 = 256;
const MAX_ROOTFS_SIZE_MIB: u32 = 65_536;
const MAX_BOOT_ARGS_BYTES: usize = 2_048;
const MAX_DNS_SERVERS: usize = 3;

impl FirecrackerConfig {
    /// Validate Firecracker deployer settings before registering a template.
    pub fn validate(&self) -> Result<(), DeployError> {
        if !is_clean_absolute_path(&self.firecracker_bin)
            || !is_clean_absolute_path(&self.state_dir)
            || !is_clean_absolute_path(&self.kernel_image_path)
            || !(1..=32).contains(&self.vcpus)
            || !(128..=131_072).contains(&self.memory_mib)
        {
            return Err(DeployError::Invalid);
        }
        if let Some(sha) = &self.kernel_image_sha256
            && !deployer_oci::is_valid_sha256_hex(sha)
        {
            return Err(DeployError::Invalid);
        }
        if let Some(jailer) = &self.jailer {
            if !is_clean_absolute_path(&jailer.bin) {
                return Err(DeployError::Invalid);
            }
            if (jailer.uid == 0 || jailer.gid == 0) && !jailer.allow_root {
                return Err(DeployError::Invalid);
            }
        }
        if let Some(boot_args) = &self.boot_args
            && (boot_args.is_empty()
                || boot_args.len() > MAX_BOOT_ARGS_BYTES
                || is_ascii_control_present(boot_args))
        {
            return Err(DeployError::Invalid);
        }

        self.validate_boot_source()?;
        self.validate_network()?;
        self.validate_tool_overrides()
    }

    fn validate_boot_source(&self) -> Result<(), DeployError> {
        match (&self.image, &self.rootfs_image_path) {
            (Some(image), None) => {
                if self.rootfs_image_sha256.is_some() {
                    return Err(DeployError::Invalid);
                }
                orch_image_ref::ensure_digest_pinned(image).map_err(|_| DeployError::Invalid)?;
                if let Some(size) = self.rootfs_size_mib
                    && !(MIN_ROOTFS_SIZE_MIB..=MAX_ROOTFS_SIZE_MIB).contains(&size)
                {
                    return Err(DeployError::Invalid);
                }
                if let Some(args) = &self.boot_args
                    && is_kernel_param_present(args, "init=")
                {
                    return Err(DeployError::Invalid);
                }
                Ok(())
            }
            (None, Some(rootfs_path)) => {
                if self.rootfs_size_mib.is_some() || !is_clean_absolute_path(rootfs_path) {
                    return Err(DeployError::Invalid);
                }
                if let Some(sha) = &self.rootfs_image_sha256
                    && !deployer_oci::is_valid_sha256_hex(sha)
                {
                    return Err(DeployError::Invalid);
                }
                Ok(())
            }
            (Some(_), Some(_)) | (None, None) => Err(DeployError::Invalid),
        }
    }

    fn validate_network(&self) -> Result<(), DeployError> {
        let prefix = &self.network.tap_prefix;
        if prefix.is_empty()
            || prefix.len() > 6
            || !prefix
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        {
            return Err(DeployError::Invalid);
        }
        if self.network.bridge.is_none() && self.network.static_ipv4.is_none() {
            return Err(DeployError::Invalid);
        }
        if let Some(bridge) = &self.network.bridge
            && (bridge.is_empty()
                || bridge.len() > 15
                || !bridge
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')))
        {
            return Err(DeployError::Invalid);
        }
        if let Some(static_cfg) = &self.network.static_ipv4 {
            let subnet = ParsedSubnet::parse(&static_cfg.subnet_cidr)?;
            if !subnet.is_usable_host(static_cfg.gateway_ip)
                || static_cfg.dns_servers.len() > MAX_DNS_SERVERS
                || static_cfg
                    .dns_servers
                    .iter()
                    .any(|ip| ip.is_unspecified() || ip.is_broadcast())
            {
                return Err(DeployError::Invalid);
            }
            if let Some(args) = &self.boot_args
                && is_kernel_param_present(args, "ip=")
            {
                return Err(DeployError::Invalid);
            }
        }
        Ok(())
    }

    fn validate_tool_overrides(&self) -> Result<(), DeployError> {
        for tool in [&self.ip_helper_bin, &self.oras_bin, &self.mkfs_ext4_bin]
            .into_iter()
            .flatten()
        {
            if !is_clean_absolute_path(tool) {
                return Err(DeployError::Invalid);
            }
        }
        Ok(())
    }

    /// Assemble effective kernel boot args with OCI init, BYO seed marker, and IPv4 configuration.
    pub(crate) fn effective_boot_args(
        &self,
        guest_ip: Option<Ipv4Addr>,
    ) -> Result<String, DeployError> {
        let mut args = self
            .boot_args
            .as_deref()
            .unwrap_or(DEFAULT_BOOT_ARGS)
            .to_owned();
        if self.is_oci_mode() {
            if is_kernel_param_present(&args, "init=") {
                return Err(DeployError::Invalid);
            }
            args.push_str(" init=/gatehouse-worker-init");
        } else if !is_kernel_param_present(&args, "mochiba.seed=") {
            args.push_str(" mochiba.seed=1");
        }

        if let Some(static_cfg) = &self.network.static_ipv4 {
            let ip = guest_ip.ok_or(DeployError::Invalid)?;
            let subnet = ParsedSubnet::parse(&static_cfg.subnet_cidr)?;
            let _ = write!(
                args,
                " ip={ip}::{}:{}::eth0:off",
                static_cfg.gateway_ip, subnet.mask
            );
        } else if !is_kernel_param_present(&args, "ip=") {
            args.push_str(" ip=dhcp");
        }

        if args.len() > MAX_BOOT_ARGS_BYTES || is_ascii_control_present(&args) {
            return Err(DeployError::Invalid);
        }
        Ok(args)
    }
}

fn is_kernel_param_present(args: &str, prefix: &str) -> bool {
    args.split_ascii_whitespace()
        .any(|token| token.starts_with(prefix))
}

fn is_clean_absolute_path(path: &Path) -> bool {
    let Some(text) = path.to_str() else {
        return false;
    };
    path.is_absolute()
        && path.parent().is_some()
        && !is_ascii_control_present(text)
        && path
            .components()
            .all(|component| matches!(component, Component::RootDir | Component::Normal(_)))
}

fn is_ascii_control_present(value: &str) -> bool {
    value.bytes().any(|byte| byte < 0x20 || byte == 0x7f)
}
