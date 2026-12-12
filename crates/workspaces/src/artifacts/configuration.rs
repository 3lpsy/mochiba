use mochiba_state::{Gatehouse, ServerError, workspace_artifacts::Artifacts};
use orch_workspace_git::{
    AcquisitionPolicy, GitAcquirer, Limits, TrustedOrigin, read_ca_pem_file,
    read_ssh_known_hosts_file,
};
use std::{collections::BTreeSet, path::Path, sync::Arc};

pub trait WorkspaceArtifactsConfiguration: Sized {
    fn with_workspace_git_env(self, data_dir: &Path) -> Result<Self, ServerError>;
    /// Only administrator deployment configuration supplies origin trust; workspace URLs never grant it.
    fn with_workspace_git(
        self,
        private_data_dir: &Path,
        origins: &[String],
    ) -> Result<Self, ServerError>;
    fn with_workspace_git_origins(
        self,
        private_data_dir: &Path,
        origins: Vec<TrustedOrigin>,
    ) -> Result<Self, ServerError>;
}

impl WorkspaceArtifactsConfiguration for Gatehouse {
    fn with_workspace_git_env(self, data_dir: &Path) -> Result<Self, ServerError> {
        let value = match std::env::var("GATEHOUSE_WORKSPACE_GIT_ORIGINS") {
            Ok(value) => value,
            Err(std::env::VarError::NotPresent) => {
                return self.with_workspace_git_origins(data_dir, Vec::new());
            }
            Err(_) => return Err(ServerError::Invalid),
        };
        let origins = value
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>();
        if origins.is_empty() {
            return self.with_workspace_git_origins(data_dir, Vec::new());
        }
        let ca_pem = optional_env_path("GATEHOUSE_WORKSPACE_GIT_CA_FILE")?
            .map(|path| read_ca_pem_file(Path::new(&path)).map_err(|_| ServerError::Invalid))
            .transpose()?;
        let ssh_known_hosts = optional_env_path("GATEHOUSE_WORKSPACE_GIT_SSH_KNOWN_HOSTS_FILE")?
            .map(|path| {
                read_ssh_known_hosts_file(Path::new(&path)).map_err(|_| ServerError::Invalid)
            })
            .transpose()?;
        let trusted = origins
            .into_iter()
            .map(|raw| {
                let origin = gatehouse_wire::workspace_git_origin(&raw, true)
                    .map_err(|_| ServerError::Invalid)?;
                Ok(TrustedOrigin {
                    ca_pem: origin
                        .starts_with("https://")
                        .then(|| ca_pem.clone())
                        .flatten(),
                    ssh_known_hosts: origin
                        .starts_with("ssh://")
                        .then(|| ssh_known_hosts.clone())
                        .flatten(),
                    origin,
                })
            })
            .collect::<Result<Vec<_>, ServerError>>()?;
        self.with_workspace_git_origins(data_dir, trusted)
    }

    fn with_workspace_git(
        self,
        private_data_dir: &Path,
        origins: &[String],
    ) -> Result<Self, ServerError> {
        let trusted = origins
            .iter()
            .map(|origin| {
                Ok(TrustedOrigin {
                    origin: gatehouse_wire::workspace_git_origin(origin, true)
                        .map_err(|_| ServerError::Invalid)?,
                    ca_pem: None,
                    ssh_known_hosts: None,
                })
            })
            .collect::<Result<Vec<_>, ServerError>>()?;
        self.with_workspace_git_origins(private_data_dir, trusted)
    }

    fn with_workspace_git_origins(
        mut self,
        private_data_dir: &Path,
        origins: Vec<TrustedOrigin>,
    ) -> Result<Self, ServerError> {
        if origins.len() > 256 {
            return Err(ServerError::Invalid);
        }
        let trusted_origins = origins
            .into_iter()
            .map(|mut entry| {
                entry.origin = gatehouse_wire::workspace_git_origin(&entry.origin, true)
                    .map_err(|_| ServerError::Invalid)?;
                Ok(entry)
            })
            .collect::<Result<Vec<_>, ServerError>>()?;
        let directory =
            mochiba_state::workspace_artifacts::CacheDirectory::create(private_data_dir)?;
        let origin_keys: BTreeSet<String> = trusted_origins
            .iter()
            .map(|entry| entry.origin.clone())
            .collect();
        let ssh_known_hosts_origins: BTreeSet<String> = trusted_origins
            .iter()
            .filter(|entry| entry.origin.starts_with("ssh://") && entry.ssh_known_hosts.is_some())
            .map(|entry| entry.origin.clone())
            .collect();
        let acquirer = GitAcquirer::new(
            directory.path(),
            AcquisitionPolicy {
                trusted_origins,
                limits: Limits::default(),
            },
        )
        .map_err(|_| ServerError::Invalid)?;
        self.workspace_artifacts = Some(Arc::new(Artifacts::new(
            acquirer,
            origin_keys,
            ssh_known_hosts_origins,
            directory,
        )));
        Ok(self)
    }
}

fn optional_env_path(name: &str) -> Result<Option<String>, ServerError> {
    match std::env::var(name) {
        Ok(value) => {
            let trimmed = value.trim();
            Ok((!trimmed.is_empty()).then(|| trimmed.to_owned()))
        }
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(_) => Err(ServerError::Invalid),
    }
}
