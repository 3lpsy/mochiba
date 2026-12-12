use deployer::DeployError;
use serde::Deserialize;
use std::path::{Component, Path, PathBuf};
use url::Url;
use uuid::Uuid;

const MAX_OCI_DISK_MIB: u32 = 65_536;
const MAX_BOOT_ARGS_BYTES: usize = 4_096;

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FiremageRemoteRootfs {
    pub url: Url,
    pub sha256: String,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FiremageConfig {
    pub api: Url,
    pub owner_id: Uuid,
    pub token_file: PathBuf,
    pub ca_file: Option<PathBuf>,
    pub network_id: Uuid,
    pub egress_policy_id: Uuid,
    pub upstream_proxy_id: Uuid,
    pub kernel: String,
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default)]
    pub disk_mib: Option<u32>,
    #[serde(default)]
    pub rootfs_remote: Option<FiremageRemoteRootfs>,
    #[serde(default)]
    pub rootfs_local_path: Option<PathBuf>,
    #[serde(default)]
    pub boot_args: Option<String>,
    pub memory_mib: u32,
    pub vcpus: u8,
}

pub(crate) enum RootfsMode<'a> {
    Oci { image: &'a str, disk_mib: u32 },
    Remote(&'a FiremageRemoteRootfs),
    Local(&'a Path),
}

impl FiremageConfig {
    pub(crate) fn rootfs_mode(&self) -> Result<RootfsMode<'_>, DeployError> {
        match (
            self.image.as_deref(),
            self.disk_mib,
            self.rootfs_remote.as_ref(),
            self.rootfs_local_path.as_deref(),
        ) {
            (Some(image), Some(disk_mib), None, None)
                if orch_image_ref::ensure_digest_pinned(image).is_ok()
                    && (256..=MAX_OCI_DISK_MIB).contains(&disk_mib) =>
            {
                Ok(RootfsMode::Oci { image, disk_mib })
            }
            (None, None, Some(remote), None) if is_valid_remote_rootfs(remote) => {
                Ok(RootfsMode::Remote(remote))
            }
            (None, None, None, Some(local)) if is_valid_local_rootfs(local) => {
                Ok(RootfsMode::Local(local))
            }
            _ => Err(DeployError::Invalid),
        }
    }

    pub fn validate(&self) -> Result<(), DeployError> {
        if self.api.scheme() != "https"
            || self.api.host_str().is_none()
            || self.api.path() != "/"
            || !self.api.username().is_empty()
            || self.api.password().is_some()
            || self.api.query().is_some()
            || self.api.fragment().is_some()
            || !self.token_file.is_absolute()
            || self.ca_file.as_ref().is_some_and(|p| !p.is_absolute())
            || [
                self.owner_id,
                self.network_id,
                self.egress_policy_id,
                self.upstream_proxy_id,
            ]
            .iter()
            .any(Uuid::is_nil)
            || !self
                .kernel
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
            || self.kernel.len() > 128
            || !self
                .kernel
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            || !(1..=32).contains(&self.vcpus)
            || !(128..=131_072).contains(&self.memory_mib)
            || self
                .boot_args
                .as_deref()
                .is_some_and(|args| !is_valid_boot_args(args))
        {
            return Err(DeployError::Invalid);
        }
        self.rootfs_mode().map(|_| ())
    }
}

fn is_valid_remote_rootfs(remote: &FiremageRemoteRootfs) -> bool {
    remote.url.scheme() == "https"
        && remote.url.host_str().is_some()
        && remote.url.username().is_empty()
        && remote.url.password().is_none()
        && remote.url.query().is_none()
        && remote.url.fragment().is_none()
        && remote.sha256.len() == 64
        && remote.sha256.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_valid_local_rootfs(path: &Path) -> bool {
    path.is_absolute()
        && path.parent().is_some()
        && path
            .components()
            .all(|component| matches!(component, Component::RootDir | Component::Normal(_)))
        && path
            .to_str()
            .is_some_and(|text| !text.is_empty() && !text.bytes().any(|b| b < 0x20 || b == 0x7f))
}

fn is_valid_boot_args(args: &str) -> bool {
    !args.is_empty()
        && args.len() <= MAX_BOOT_ARGS_BYTES
        && !args.bytes().any(|b| b < 0x20 || b == 0x7f)
}
