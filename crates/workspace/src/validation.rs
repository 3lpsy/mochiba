use crate::{Durability, PlacementPolicy, TransferPolicy, Workspace, WorkspaceSource};
use gatehouse_wire::EnsureValid;

#[derive(Debug, thiserror::Error)]
#[error("invalid workspace field: {0}")]
pub struct WorkspaceError(pub &'static str);

/// The store's record-name rule (`gatehouse_store::is_record_name`); this crate stays store-free.
pub(crate) fn ensure_id(value: &str) -> Result<(), WorkspaceError> {
    if value.is_empty()
        || value.len() > 128
        || !value.as_bytes()[0].is_ascii_alphanumeric()
        || !value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
    {
        return Err(WorkspaceError("id"));
    }
    Ok(())
}

impl Workspace {
    /// Bind acquisition credentials to the complete canonical repository URL, including its path.
    pub fn git_credential_recipient(&self) -> Result<Option<String>, WorkspaceError> {
        let WorkspaceSource::Git { repository, .. } = &self.source else {
            return Ok(None);
        };
        gatehouse_wire::git_credential_recipient(repository)
            .map(Some)
            .map_err(|_| WorkspaceError("source.repository"))
    }

    pub fn ensure_valid(&self) -> Result<(), WorkspaceError> {
        ensure_id(&self.id)?;
        self.owner_id
            .ensure_valid()
            .map_err(|_| WorkspaceError("owner_id"))?;
        if self.label.trim().is_empty()
            || self.label.len() > 128
            || self.label.chars().any(char::is_control)
        {
            return Err(WorkspaceError("label"));
        }
        if self.allowed_profiles.is_empty() || self.allowed_profiles.len() > 256 {
            return Err(WorkspaceError("allowed_profiles"));
        }
        for id in &self.allowed_profiles {
            id.ensure_valid()
                .map_err(|_| WorkspaceError("allowed_profiles"))?;
        }
        if self.access.users.len() > 256 || self.access.teams.len() > 256 {
            return Err(WorkspaceError("access"));
        }
        for id in &self.access.users {
            id.ensure_valid()
                .map_err(|_| WorkspaceError("access.users"))?;
        }
        for id in &self.access.teams {
            ensure_id(id)?;
        }
        match &self.placement {
            PlacementPolicy::Orchestrator { machine_id } => ensure_id(machine_id)?,
            PlacementPolicy::Eligible { machine_ids } => {
                if machine_ids.len() > 256 {
                    return Err(WorkspaceError("placement.machine_ids"));
                }
                for id in machine_ids {
                    ensure_id(id)?;
                }
            }
            PlacementPolicy::SharedStorage { storage_id } => ensure_id(storage_id)?,
        }
        self.ensure_source()?;
        self.transfer.ensure_valid()
    }

    fn ensure_source(&self) -> Result<(), WorkspaceError> {
        match &self.source {
            WorkspaceSource::LocalDirectory { machine_id, path } => {
                ensure_id(machine_id)?;
                if self.durability != Durability::Borrowed
                    || self.placement
                        != (PlacementPolicy::Orchestrator {
                            machine_id: machine_id.clone(),
                        })
                    || !is_absolute_clean(path)
                {
                    return Err(WorkspaceError("source.local_directory"));
                }
            }
            WorkspaceSource::Git {
                repository,
                reference,
                credential_id,
                ssh_known_hosts,
                ca_pem,
                ..
            } => {
                ensure_repository(repository)?;
                if let Some(known_hosts) = ssh_known_hosts
                    && (!repository.starts_with("ssh://")
                        || gatehouse_wire::ensure_ssh_known_hosts(known_hosts).is_err())
                {
                    return Err(WorkspaceError("source.ssh_known_hosts"));
                }
                if let Some(pem) = ca_pem
                    && (!repository.starts_with("https://")
                        || gatehouse_wire::ensure_ca_pem(pem).is_err())
                {
                    return Err(WorkspaceError("source.ca_pem"));
                }
                if reference.is_empty()
                    || reference.len() > 256
                    || reference.starts_with(['-', '/'])
                    || reference
                        .chars()
                        .any(|c| c.is_whitespace() || c.is_control())
                    || reference.contains("..")
                    || reference.contains("@{")
                    || reference.ends_with(['.', '/'])
                    || reference == "@"
                    || reference.split('/').any(|part| {
                        part.is_empty()
                            || part.starts_with('.')
                            || part.strip_suffix(".lock").is_some()
                    })
                    || reference.chars().any(|c| "~^:?*[\\".contains(c))
                {
                    return Err(WorkspaceError("source.reference"));
                }
                if let Some(id) = credential_id {
                    ensure_id(id)?;
                }
                if self.durability == Durability::Borrowed {
                    return Err(WorkspaceError("durability"));
                }
            }
            WorkspaceSource::Empty if self.durability == Durability::Borrowed => {
                return Err(WorkspaceError("durability"));
            }
            WorkspaceSource::Empty => {}
        }
        Ok(())
    }
}

impl TransferPolicy {
    pub fn ensure_valid(&self) -> Result<(), WorkspaceError> {
        if self.max_file_bytes == 0
            || self.max_snapshot_bytes < self.max_file_bytes
            || self.max_snapshot_bytes > 1024 * 1024 * 1024 * 1024
            || self.excludes.len() > 256
            || self.excludes.iter().any(|p| {
                p.is_empty()
                    || p.len() > 1024
                    || p.chars().any(char::is_control)
                    || p.starts_with('/')
                    || p.split('/').any(|part| part == "..")
            })
        {
            return Err(WorkspaceError("transfer"));
        }
        Ok(())
    }
}

pub(crate) fn is_absolute_clean(path: &str) -> bool {
    path.starts_with('/')
        && path.len() <= 4096
        && !path.chars().any(char::is_control)
        && !path.contains('\\')
        && !path.contains("//")
        && path.split('/').all(|part| part != "." && part != "..")
}

fn ensure_repository(value: &str) -> Result<(), WorkspaceError> {
    gatehouse_wire::canonical_git_repository(value)
        .map(|_| ())
        .map_err(|_| WorkspaceError("source.repository"))
}
