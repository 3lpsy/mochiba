use crate::CoreError;
use gatehouse_wire::{WorkspaceBinding, WorkspacePrepared};
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    path::Path,
};

#[derive(Serialize, Deserialize)]
pub(super) struct PlacementIdentity {
    pub workspace_id: String,
    pub placement_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage_id: Option<String>,
    pub generation: u64,
    pub path: String,
    pub device: u64,
    pub inode: u64,
    #[serde(default)]
    pub git: Option<GitIdentity>,
}
#[derive(Serialize, Deserialize)]
pub(super) struct GitIdentity {
    pub repository: String,
    pub reference: String,
    pub commit: String,
}
impl PlacementIdentity {
    pub(super) fn load(marker: &Path) -> Result<Option<Self>, CoreError> {
        use std::os::unix::fs::OpenOptionsExt;
        let input = match std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(nix::libc::O_NOFOLLOW)
            .open(marker)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(CoreError::io("read workspace identity", error)),
        };
        let mut bytes = Vec::new();
        input
            .take(16385)
            .read_to_end(&mut bytes)
            .map_err(|e| CoreError::io("read workspace identity", e))?;
        if bytes.len() > 16384 {
            return Err(CoreError::Conflict("workspace identity exceeds limit"));
        }
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| CoreError::Conflict("workspace identity is invalid"))
    }
    pub(super) fn ensure_binding(&self, binding: &WorkspaceBinding) -> Result<(), CoreError> {
        let (device, inode) =
            orch_filesystem::AssetRoot::new(Path::new(&binding.path))?.identity()?;
        let is_shared = binding.storage_id.is_some();
        let identity_ok = if is_shared {
            self.storage_id == binding.storage_id
                && binding.generation >= self.generation
                && self.inode == inode
        } else {
            self.storage_id.is_none()
                && self.generation == binding.generation
                && self.path == binding.path
                && (self.device, self.inode) == (device, inode)
        };
        if self.workspace_id != binding.workspace_id
            || self.placement_id != binding.placement_id
            || !identity_ok
        {
            return Err(CoreError::Conflict(
                "workspace placement changed; recovery required",
            ));
        }
        match (&self.git, &binding.git) {
            (None, None) => {}
            (Some(actual), Some(expected))
                if actual.repository == expected.repository
                    && actual.reference == expected.reference
                    && expected
                        .expected_commit
                        .as_ref()
                        .is_none_or(|commit| commit.eq_ignore_ascii_case(&actual.commit)) => {}
            _ => {
                return Err(CoreError::Conflict(
                    "workspace Git origin or commit changed; recovery required",
                ));
            }
        }
        Ok(())
    }
    pub(super) fn publish(&self, marker: &Path) -> Result<(), CoreError> {
        let mut output = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(marker)
            .map_err(|e| CoreError::io("create workspace identity", e))?;
        output
            .write_all(
                &serde_json::to_vec(self)
                    .map_err(|_| CoreError::Conflict("workspace identity encoding"))?,
            )
            .map_err(|e| CoreError::io("write workspace identity", e))?;
        output
            .sync_all()
            .map_err(|e| CoreError::io("sync workspace identity", e))
    }
    pub(super) fn advance_generation(
        &mut self,
        marker: &Path,
        binding: &WorkspaceBinding,
    ) -> Result<(), CoreError> {
        if binding.generation <= self.generation {
            return Ok(());
        }
        self.generation = binding.generation;
        self.path.clone_from(&binding.path);
        let parent = marker
            .parent()
            .ok_or(CoreError::Conflict("workspace identity directory missing"))?;
        let tmp = parent.join(format!(
            ".workspace-{}-{}.tmp",
            self.placement_id,
            gatehouse_wire::RequestId::new()
        ));
        self.publish(&tmp)?;
        std::fs::rename(&tmp, marker).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            CoreError::io("advance workspace identity", e)
        })
    }
    pub(super) fn prepared(&self) -> Option<WorkspacePrepared> {
        self.git.as_ref().map(|git| WorkspacePrepared {
            workspace_id: self.workspace_id.clone(),
            placement_id: self.placement_id.clone(),
            generation: self.generation,
            commit: git.commit.clone(),
        })
    }
}
