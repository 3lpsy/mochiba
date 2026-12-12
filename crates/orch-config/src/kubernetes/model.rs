use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::{ConfigArgs, KubernetesDnsPolicy};

const DEFAULT_TOKEN_FILE: &str = "/var/run/secrets/kubernetes.io/serviceaccount/token";
const DEFAULT_CA_FILE: &str = "/var/run/secrets/kubernetes.io/serviceaccount/ca.crt";

/// Resolved configuration for the Kubernetes / k3s execution backend.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::struct_excessive_bools)]
pub struct KubernetesRuntimeConfig {
    pub api_url: Option<String>,
    pub namespace: String,
    pub token_file: PathBuf,
    pub ca_file: PathBuf,
    pub default_image: Option<String>,
    pub memory_bytes: u64,
    pub cpu_cores: f64,
    pub ephemeral_storage_bytes: u64,
    pub tmpfs_bytes: u64,
    pub uid: u32,
    pub gid: u32,
    pub runtime_class_name: Option<String>,
    pub service_account_name: Option<String>,
    pub dns_policy: KubernetesDnsPolicy,
    pub dns_nameservers: Vec<String>,
    pub dns_searches: Vec<String>,
    pub image_pull_secrets: Vec<String>,
    pub active_deadline_seconds: Option<u64>,
    pub termination_grace_seconds: u64,
    pub is_network_policy_enforcement_enabled: bool,
    pub is_network_policy_cluster_dns_allowed: bool,
    pub is_exec_pty_enabled: bool,
    pub is_port_forward_enabled: bool,
    pub workspace_secret_max_bytes: usize,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct KubernetesSection {
    pub api_url: Option<String>,
    pub namespace: Option<String>,
    pub token_file: Option<PathBuf>,
    pub ca_file: Option<PathBuf>,
    pub default_image: Option<String>,
    pub memory_bytes: Option<u64>,
    pub cpu_cores: Option<f64>,
    pub ephemeral_storage_bytes: Option<u64>,
    pub tmpfs_bytes: Option<u64>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    pub runtime_class_name: Option<String>,
    pub service_account_name: Option<String>,
    pub dns_policy: Option<KubernetesDnsPolicy>,
    pub dns_nameservers: Option<Vec<String>>,
    pub dns_searches: Option<Vec<String>>,
    pub image_pull_secrets: Option<Vec<String>>,
    pub active_deadline_seconds: Option<u64>,
    pub termination_grace_seconds: Option<u64>,
    pub network_policy_enforcement: Option<bool>,
    pub network_policy_allow_cluster_dns: Option<bool>,
    pub enable_exec_pty: Option<bool>,
    pub enable_port_forward: Option<bool>,
    pub workspace_secret_max_bytes: Option<usize>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct PartialKubernetesConfig {
    pub api_url: Option<String>,
    pub namespace: Option<String>,
    pub token_file: Option<PathBuf>,
    pub ca_file: Option<PathBuf>,
    pub default_image: Option<String>,
    pub memory_bytes: Option<u64>,
    pub cpu_cores: Option<f64>,
    pub ephemeral_storage_bytes: Option<u64>,
    pub tmpfs_bytes: Option<u64>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    pub runtime_class_name: Option<String>,
    pub service_account_name: Option<String>,
    pub dns_policy: Option<KubernetesDnsPolicy>,
    pub dns_nameservers: Option<Vec<String>>,
    pub dns_searches: Option<Vec<String>>,
    pub image_pull_secrets: Option<Vec<String>>,
    pub active_deadline_seconds: Option<u64>,
    pub termination_grace_seconds: Option<u64>,
    pub network_policy_enforcement: Option<bool>,
    pub network_policy_allow_cluster_dns: Option<bool>,
    pub enable_exec_pty: Option<bool>,
    pub enable_port_forward: Option<bool>,
    pub workspace_secret_max_bytes: Option<usize>,
}

impl PartialKubernetesConfig {
    pub fn from_section(section: KubernetesSection) -> Self {
        Self {
            api_url: section.api_url,
            namespace: section.namespace,
            token_file: section.token_file,
            ca_file: section.ca_file,
            default_image: section.default_image,
            memory_bytes: section.memory_bytes,
            cpu_cores: section.cpu_cores,
            ephemeral_storage_bytes: section.ephemeral_storage_bytes,
            tmpfs_bytes: section.tmpfs_bytes,
            uid: section.uid,
            gid: section.gid,
            runtime_class_name: section.runtime_class_name,
            service_account_name: section.service_account_name,
            dns_policy: section.dns_policy,
            dns_nameservers: section.dns_nameservers,
            dns_searches: section.dns_searches,
            image_pull_secrets: section.image_pull_secrets,
            active_deadline_seconds: section.active_deadline_seconds,
            termination_grace_seconds: section.termination_grace_seconds,
            network_policy_enforcement: section.network_policy_enforcement,
            network_policy_allow_cluster_dns: section.network_policy_allow_cluster_dns,
            enable_exec_pty: section.enable_exec_pty,
            enable_port_forward: section.enable_port_forward,
            workspace_secret_max_bytes: section.workspace_secret_max_bytes,
        }
    }

    pub fn from_args(args: &ConfigArgs) -> Self {
        Self {
            api_url: args.kubernetes_api_url.clone(),
            namespace: args.kubernetes_namespace.clone(),
            token_file: args.kubernetes_token_file.clone(),
            ca_file: args.kubernetes_ca_file.clone(),
            default_image: args.kubernetes_default_image.clone(),
            memory_bytes: args.kubernetes_memory_bytes,
            cpu_cores: args.kubernetes_cpu_cores,
            ephemeral_storage_bytes: args.kubernetes_ephemeral_storage_bytes,
            tmpfs_bytes: args.kubernetes_tmpfs_bytes,
            uid: args.kubernetes_uid,
            gid: args.kubernetes_gid,
            runtime_class_name: args.kubernetes_runtime_class_name.clone(),
            service_account_name: args.kubernetes_service_account_name.clone(),
            dns_policy: args.kubernetes_dns_policy,
            dns_nameservers: args.kubernetes_dns_nameservers.clone(),
            dns_searches: args.kubernetes_dns_searches.clone(),
            image_pull_secrets: args.kubernetes_image_pull_secrets.clone(),
            active_deadline_seconds: args.kubernetes_active_deadline_seconds,
            termination_grace_seconds: args.kubernetes_termination_grace_seconds,
            network_policy_enforcement: None,
            network_policy_allow_cluster_dns: None,
            enable_exec_pty: None,
            enable_port_forward: None,
            workspace_secret_max_bytes: None,
        }
    }

    pub fn merge(&mut self, higher: Self) {
        macro_rules! replace {
            ($($field:ident),+ $(,)?) => {
                $(if higher.$field.is_some() { self.$field = higher.$field; })+
            };
        }
        replace!(
            api_url,
            namespace,
            token_file,
            ca_file,
            default_image,
            memory_bytes,
            cpu_cores,
            ephemeral_storage_bytes,
            tmpfs_bytes,
            uid,
            gid,
            runtime_class_name,
            service_account_name,
            dns_policy,
            dns_nameservers,
            dns_searches,
            image_pull_secrets,
            active_deadline_seconds,
            termination_grace_seconds,
            network_policy_enforcement,
            network_policy_allow_cluster_dns,
            enable_exec_pty,
            enable_port_forward,
            workspace_secret_max_bytes,
        );
    }

    pub fn absolutize_paths(&mut self, base: &Path) {
        for path in [&mut self.token_file, &mut self.ca_file]
            .into_iter()
            .flatten()
        {
            if !path.as_os_str().is_empty() && !path.is_absolute() {
                *path = base.join(&*path);
            }
        }
    }

    pub fn resolve(self) -> KubernetesRuntimeConfig {
        KubernetesRuntimeConfig {
            api_url: self.api_url,
            namespace: self.namespace.unwrap_or_else(|| "default".to_owned()),
            token_file: self
                .token_file
                .unwrap_or_else(|| PathBuf::from(DEFAULT_TOKEN_FILE)),
            ca_file: self
                .ca_file
                .unwrap_or_else(|| PathBuf::from(DEFAULT_CA_FILE)),
            default_image: self.default_image,
            memory_bytes: self.memory_bytes.unwrap_or(4 * 1024 * 1024 * 1024),
            cpu_cores: self.cpu_cores.unwrap_or(2.0),
            ephemeral_storage_bytes: self.ephemeral_storage_bytes.unwrap_or(1024 * 1024 * 1024),
            tmpfs_bytes: self.tmpfs_bytes.unwrap_or(64 * 1_048_576),
            uid: self.uid.unwrap_or(10_001),
            gid: self.gid.unwrap_or(10_001),
            runtime_class_name: self.runtime_class_name,
            service_account_name: self.service_account_name,
            dns_policy: self.dns_policy.unwrap_or(KubernetesDnsPolicy::ClusterFirst),
            dns_nameservers: self.dns_nameservers.unwrap_or_default(),
            dns_searches: self.dns_searches.unwrap_or_default(),
            image_pull_secrets: self.image_pull_secrets.unwrap_or_default(),
            active_deadline_seconds: self.active_deadline_seconds,
            termination_grace_seconds: self.termination_grace_seconds.unwrap_or(30),
            is_network_policy_enforcement_enabled: self.network_policy_enforcement.unwrap_or(false),
            is_network_policy_cluster_dns_allowed: self
                .network_policy_allow_cluster_dns
                .unwrap_or(true),
            is_exec_pty_enabled: self.enable_exec_pty.unwrap_or(true),
            is_port_forward_enabled: self.enable_port_forward.unwrap_or(true),
            workspace_secret_max_bytes: self.workspace_secret_max_bytes.unwrap_or(786_432),
        }
    }
}
