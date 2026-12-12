use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use deployer::{Backend, Bootstrap, DeployError};
use tokio::fs;
use uuid::Uuid;

use crate::LibvirtConfig;
use crate::prepare::prepare_and_start;

struct DirRollbackGuard {
    dir: PathBuf,
    armed: bool,
}

impl DirRollbackGuard {
    const fn new(dir: PathBuf) -> Self {
        Self { dir, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for DirRollbackGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = deployer_oci::remove_dir_all_nofollow(&self.dir);
        }
    }
}

impl LibvirtConfig {
    async fn ensure_directory(&self) -> Result<(), DeployError> {
        self.validate()?;
        let metadata = fs::symlink_metadata(&self.directory)
            .await
            .map_err(|_| DeployError::Unavailable)?;
        let current_uid = nix::unistd::geteuid().as_raw();
        if metadata.file_type().is_symlink()
            || !metadata.is_dir()
            || metadata.uid() != current_uid
            || metadata.permissions().mode() & 0o022 != 0
            || fs::canonicalize(&self.directory)
                .await
                .map_err(|_| DeployError::Unavailable)?
                != self.directory
        {
            return Err(DeployError::Invalid);
        }
        Ok(())
    }
}

async fn remove_slot_dir_nofollow(dir: &Path) -> Result<(), DeployError> {
    let path = dir.to_path_buf();
    tokio::task::spawn_blocking(move || deployer_oci::remove_dir_all_nofollow(&path))
        .await
        .map_err(|_| DeployError::Unavailable)?
}

#[async_trait]
impl Backend for LibvirtConfig {
    async fn provision(&self, id: Uuid, bootstrap: &Bootstrap) -> Result<(), DeployError> {
        self.ensure_directory().await?;
        let dir = self.directory.join(Bootstrap::machine_name(id));
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700).create(&dir).await.map_err(|error| {
            if error.kind() == ErrorKind::AlreadyExists {
                DeployError::Conflict
            } else {
                DeployError::Unavailable
            }
        })?;

        let mut guard = DirRollbackGuard::new(dir.clone());
        match prepare_and_start(self, id, bootstrap, &dir).await {
            Ok(()) => {
                guard.disarm();
                Ok(())
            }
            Err(error) => {
                if self.is_domain_present(id).await.unwrap_or(false) {
                    let _ = self.stop_and_undefine(id).await;
                }
                let _ = remove_slot_dir_nofollow(&dir).await;
                guard.disarm();
                Err(error)
            }
        }
    }

    async fn destroy(&self, id: Uuid) -> Result<(), DeployError> {
        self.ensure_directory().await?;
        if self.is_domain_present(id).await? {
            self.stop_and_undefine(id).await?;
        }
        remove_slot_dir_nofollow(&self.directory.join(Bootstrap::machine_name(id))).await
    }

    async fn list_managed(&self) -> Result<Vec<Uuid>, DeployError> {
        self.ensure_directory().await?;
        let mut managed = BTreeSet::new();

        let mut entries = fs::read_dir(&self.directory)
            .await
            .map_err(|_| DeployError::Unavailable)?;
        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|_| DeployError::Unavailable)?
        {
            if let Some(name) = entry.file_name().to_str()
                && let Some(id) = Bootstrap::parse_machine_name(name)
            {
                managed.insert(id);
            }
        }

        for uuid in self.list_domain_uuids().await? {
            if self.domain_name(uuid).await?.as_deref()
                == Some(Bootstrap::machine_name(uuid).as_str())
                && self
                    .domain_directory(uuid)
                    .await
                    .is_none_or(|dir| dir == self.directory)
            {
                managed.insert(uuid);
            }
        }

        Ok(managed.into_iter().collect())
    }
}
