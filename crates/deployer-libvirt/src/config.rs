use std::path::{Component, Path, PathBuf};

use deployer::DeployError;
use serde::Deserialize;

pub(crate) const DEFAULT_KERNEL_CMDLINE: &str =
    "console=ttyS0 root=/dev/vda rw ip=dhcp init=/gatehouse-worker-init";
pub(crate) const DEFAULT_DISK_MIB: u32 = 8_192;
const MIN_DISK_MIB: u32 = 256;
const MAX_DISK_MIB: u32 = 65_536;
const MAX_CMDLINE_BYTES: usize = 2_048;

#[derive(Clone, Debug)]
pub(crate) struct LibvirtTools {
    pub(crate) virsh: PathBuf,
    pub(crate) oras: PathBuf,
    pub(crate) qemu_img: PathBuf,
    pub(crate) cloud_localds: PathBuf,
    pub(crate) mkfs_ext4: PathBuf,
}

impl Default for LibvirtTools {
    fn default() -> Self {
        Self {
            virsh: PathBuf::from("virsh"),
            oras: PathBuf::from("oras"),
            qemu_img: PathBuf::from("qemu-img"),
            cloud_localds: PathBuf::from("cloud-localds"),
            mkfs_ext4: PathBuf::from("mkfs.ext4"),
        }
    }
}

/// Configuration for provisioning on-demand worker VMs with libvirt.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LibvirtConfig {
    /// OCI repository and digest of a raw boot disk blob (mutually exclusive with `image`).
    #[serde(default)]
    pub disk_blob: Option<String>,
    /// Digest-pinned OCI container image for direct-kernel-boot worker VMs.
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default)]
    pub kernel_path: Option<PathBuf>,
    #[serde(default)]
    pub kernel_sha256: Option<String>,
    #[serde(default)]
    pub initrd_path: Option<PathBuf>,
    #[serde(default)]
    pub kernel_cmdline: Option<String>,
    #[serde(default)]
    pub disk_mib: Option<u32>,
    #[serde(default)]
    pub nwfilter: Option<String>,
    pub connection: String,
    pub network: String,
    pub directory: PathBuf,
    pub vcpus: u16,
    pub memory_mib: u32,
    #[serde(skip)]
    pub(crate) tools: LibvirtTools,
}

impl LibvirtConfig {
    pub fn validate(&self) -> Result<(), DeployError> {
        if !matches!(
            self.connection.as_str(),
            "qemu:///session" | "qemu:///system" | "qemu+unix:///session" | "qemu+unix:///system"
        ) || !is_valid_identifier(&self.network)
            || !is_clean_absolute_path(&self.directory)
            || !(1..=64).contains(&self.vcpus)
            || !(128..=262_144).contains(&self.memory_mib)
        {
            return Err(DeployError::Invalid);
        }
        if let Some(nwfilter) = &self.nwfilter
            && !is_valid_identifier(nwfilter)
        {
            return Err(DeployError::Invalid);
        }

        match (&self.disk_blob, &self.image) {
            (Some(disk_blob), None) => {
                // Reject OCI-only fields explicitly in disk_blob mode.
                if self.kernel_path.is_some()
                    || self.kernel_sha256.is_some()
                    || self.initrd_path.is_some()
                    || self.kernel_cmdline.is_some()
                    || self.disk_mib.is_some()
                {
                    return Err(DeployError::Invalid);
                }
                orch_image_ref::ensure_digest_pinned(disk_blob).map_err(|_| DeployError::Invalid)
            }
            (None, Some(image)) => {
                orch_image_ref::ensure_digest_pinned(image).map_err(|_| DeployError::Invalid)?;
                let kernel_path = self.kernel_path.as_deref().ok_or(DeployError::Invalid)?;
                if !is_clean_absolute_path(kernel_path) {
                    return Err(DeployError::Invalid);
                }
                if let Some(initrd) = &self.initrd_path
                    && !is_clean_absolute_path(initrd)
                {
                    return Err(DeployError::Invalid);
                }
                if let Some(sha256) = &self.kernel_sha256
                    && !deployer_oci::is_valid_sha256_hex(sha256)
                {
                    return Err(DeployError::Invalid);
                }
                if let Some(cmdline) = &self.kernel_cmdline
                    && (cmdline.is_empty()
                        || cmdline.len() > MAX_CMDLINE_BYTES
                        || is_ascii_control_present(cmdline))
                {
                    return Err(DeployError::Invalid);
                }
                if let Some(disk_mib) = self.disk_mib
                    && !(MIN_DISK_MIB..=MAX_DISK_MIB).contains(&disk_mib)
                {
                    return Err(DeployError::Invalid);
                }
                Ok(())
            }
            (Some(_), Some(_)) | (None, None) => Err(DeployError::Invalid),
        }
    }

    pub(crate) const fn is_oci_mode(&self) -> bool {
        self.image.is_some()
    }

    pub(crate) fn effective_disk_mib(&self) -> u32 {
        self.disk_mib.unwrap_or(DEFAULT_DISK_MIB)
    }

    pub(crate) fn effective_cmdline(&self) -> &str {
        self.kernel_cmdline
            .as_deref()
            .unwrap_or(DEFAULT_KERNEL_CMDLINE)
    }
}

fn is_valid_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 63
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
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

pub(crate) fn is_ascii_control_present(value: &str) -> bool {
    value.bytes().any(|byte| byte < 0x20 || byte == 0x7f)
}
