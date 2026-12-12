use deployer::DeployError;
use serde::Deserialize;
use std::path::PathBuf;
use url::Url;

const MAX_IMAGE_PULL_SECRETS: usize = 16;

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KubernetesConfig {
    pub api: Url,
    pub namespace: String,
    pub token_file: PathBuf,
    pub ca_file: PathBuf,
    pub image: String,
    pub cpu_millis: u32,
    pub memory_mib: u32,
    #[serde(default)]
    pub service_account: Option<String>,
    #[serde(default)]
    pub automount_service_account_token: Option<bool>,
    #[serde(default)]
    pub runtime_class_name: Option<String>,
    #[serde(default)]
    pub image_pull_secrets: Vec<String>,
    #[serde(default)]
    pub ephemeral_storage_mib: Option<u32>,
}

impl KubernetesConfig {
    pub fn validate(&self) -> Result<(), DeployError> {
        let name = self.namespace.as_bytes();
        // Reject automounting the default ServiceAccount token unless an explicit account is set.
        if self.api.scheme() != "https"
            || self.api.host().is_none()
            || self.api.path() != "/"
            || self.api.query().is_some()
            || self.api.fragment().is_some()
            || !self.api.username().is_empty()
            || self.api.password().is_some()
            || !is_dns_label(name)
            || !self.token_file.is_absolute()
            || !self.ca_file.is_absolute()
            || !(10..=64_000).contains(&self.cpu_millis)
            || !(64..=262_144).contains(&self.memory_mib)
            || self
                .service_account
                .as_deref()
                .is_some_and(|account| !is_dns_subdomain(account))
            || (self.automount_service_account_token == Some(true)
                && self.service_account.is_none())
            || self
                .runtime_class_name
                .as_deref()
                .is_some_and(|runtime| !is_dns_subdomain(runtime))
            || self.image_pull_secrets.len() > MAX_IMAGE_PULL_SECRETS
            || self
                .image_pull_secrets
                .iter()
                .any(|secret| !is_dns_subdomain(secret))
            || self
                .ephemeral_storage_mib
                .is_some_and(|mib| !(64..=1_048_576).contains(&mib))
        {
            return Err(DeployError::Invalid);
        }
        orch_image_ref::ensure_digest_pinned(&self.image).map_err(|_| DeployError::Invalid)
    }
}

fn is_dns_subdomain(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 253
        && name.split('.').all(|part| is_dns_label(part.as_bytes()))
}

fn is_dns_label(name: &[u8]) -> bool {
    !name.is_empty()
        && name.len() <= 63
        && name[0].is_ascii_alphanumeric()
        && name[name.len() - 1].is_ascii_alphanumeric()
        && name
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}
