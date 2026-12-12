use std::{collections::BTreeMap, path::PathBuf};

use deployer::DeployError;
use serde::Deserialize;
use url::Url;

pub(crate) const DEFAULT_ROOT_VOLUME_GIB: u16 = 20;
pub(crate) const MIN_ROOT_VOLUME_GIB: u16 = 8;
pub(crate) const MAX_ROOT_VOLUME_GIB: u16 = 512;
pub(crate) const DEFAULT_ROOT_DEVICE_NAME: &str = "/dev/xvda";
pub(crate) const DEFAULT_MAX_HOURLY_GUARD: u16 = 20;
pub(crate) const MAX_HOURLY_GUARD: u16 = 500;
pub(crate) const DEFAULT_MAX_LIFETIME_SECONDS: u64 = 14_400;
pub(crate) const MIN_LIFETIME_SECONDS: u64 = 60;
pub(crate) const MAX_LIFETIME_SECONDS: u64 = 86_400;
pub(crate) const MAX_ALLOWED_INSTANCE_TYPES: usize = 64;
pub(crate) const MAX_SECURITY_GROUPS: usize = 16;
pub(crate) const MAX_EXTRA_TAGS: usize = 46;
pub(crate) const MAX_TAG_KEY_BYTES: usize = 128;
pub(crate) const MAX_TAG_VALUE_BYTES: usize = 256;

const fn default_root_volume_gib() -> u16 {
    DEFAULT_ROOT_VOLUME_GIB
}

/// Configuration for the native AWS EC2 `SigV4` REST JIT worker deployer.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AwsEc2DeployConfig {
    pub region: String,
    pub owner_id: String,
    #[serde(default)]
    pub endpoint: Option<Url>,
    #[serde(default)]
    pub ca_file: Option<PathBuf>,
    pub credentials_file: PathBuf,
    pub ami_id: String,
    pub instance_type: String,
    pub allowed_instance_types: Vec<String>,
    pub subnet_id: String,
    pub security_group_ids: Vec<String>,
    #[serde(default)]
    pub iam_instance_profile: Option<String>,
    #[serde(default)]
    pub key_name: Option<String>,
    #[serde(default = "default_root_volume_gib")]
    pub root_volume_gib: u16,
    #[serde(default)]
    pub root_device_name: Option<String>,
    #[serde(default)]
    pub max_hourly_guard: Option<u16>,
    #[serde(default)]
    pub max_lifetime_seconds: Option<u64>,
    #[serde(default)]
    pub extra_tags: BTreeMap<String, String>,
}

impl AwsEc2DeployConfig {
    /// Returns the explicit HTTPS endpoint override or the regional EC2 endpoint.
    pub fn effective_endpoint(&self) -> Result<Url, DeployError> {
        if let Some(url) = &self.endpoint {
            return Ok(url.clone());
        }
        Url::parse(&format!("https://ec2.{}.amazonaws.com/", self.region))
            .map_err(|_| DeployError::Invalid)
    }

    /// Returns the configured EBS root device name or `/dev/xvda`.
    pub fn effective_root_device_name(&self) -> &str {
        self.root_device_name
            .as_deref()
            .unwrap_or(DEFAULT_ROOT_DEVICE_NAME)
    }

    /// Returns the rolling hourly `RunInstances` launch limit.
    pub fn effective_max_hourly_guard(&self) -> u16 {
        self.max_hourly_guard.unwrap_or(DEFAULT_MAX_HOURLY_GUARD)
    }

    /// Returns the maximum permitted template lease lifetime in seconds.
    pub fn effective_max_lifetime_seconds(&self) -> u64 {
        self.max_lifetime_seconds
            .unwrap_or(DEFAULT_MAX_LIFETIME_SECONDS)
    }
}
