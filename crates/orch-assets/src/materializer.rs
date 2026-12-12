use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use gatehouse_wire::{AssetPlacement, EnsureValid, MAX_ASSET_COLLECTION_BYTES, ResolvedAsset};

use crate::AssetError;
use crate::paths::ensure_root;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterializedAsset {
    pub path: PathBuf,
    pub placement: AssetPlacement,
    pub sha256: String,
    pub is_atomic_publication: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterializedAssets {
    pub files: Vec<MaterializedAsset>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetCleanup {
    pub removed: Vec<PathBuf>,
    pub retained: Vec<PathBuf>,
}

impl MaterializedAssets {
    /// Workspace paths may be concurrently replaced. Retention avoids unsafe compare-and-unlink.
    pub fn cleanup_workspace(&mut self) -> Result<AssetCleanup, AssetError> {
        Ok(AssetCleanup {
            removed: Vec::new(),
            retained: self
                .files
                .iter()
                .filter(|asset| asset.placement == AssetPlacement::Workspace)
                .map(|asset| asset.path.clone())
                .collect(),
        })
    }
}

#[derive(Debug, Clone)]
pub struct AssetMaterializer {
    home_root: PathBuf,
    workspace_root: PathBuf,
    max_total_bytes: usize,
}

impl AssetMaterializer {
    pub fn new(home_root: impl Into<PathBuf>, workspace_root: impl Into<PathBuf>) -> Self {
        Self {
            home_root: home_root.into(),
            workspace_root: workspace_root.into(),
            max_total_bytes: MAX_ASSET_COLLECTION_BYTES,
        }
    }

    #[must_use]
    pub fn with_max_total_bytes(mut self, max_total_bytes: usize) -> Self {
        self.max_total_bytes = max_total_bytes;
        self
    }

    pub fn materialize_for(
        &self,
        harness: gatehouse_wire::HarnessKind,
        assets: &[ResolvedAsset],
    ) -> Result<MaterializedAssets, AssetError> {
        self.materialize(&crate::resolve_harness_skills(harness, assets))
    }

    pub fn materialize(&self, assets: &[ResolvedAsset]) -> Result<MaterializedAssets, AssetError> {
        self.ensure_manifest(assets)?;
        #[cfg(not(target_os = "linux"))]
        if !assets.is_empty() {
            return Err(AssetError::UnsupportedTarget);
        }
        ensure_root(&self.home_root, true)?;
        ensure_root(&self.workspace_root, false)?;

        let mut materialized = MaterializedAssets {
            files: Vec::with_capacity(assets.len()),
        };
        #[cfg(target_os = "linux")]
        let home = orch_filesystem::AssetRoot::new(&self.home_root)
            .map_err(|_| AssetError::UnsafePath(self.home_root.clone()))?;
        #[cfg(target_os = "linux")]
        let workspace = orch_filesystem::AssetRoot::new(&self.workspace_root)
            .map_err(|_| AssetError::UnsafePath(self.workspace_root.clone()))?;
        for asset in assets {
            let root = match asset.placement {
                AssetPlacement::Home | AssetPlacement::Harness => &self.home_root,
                AssetPlacement::Workspace => &self.workspace_root,
            };
            let target = root.join(&asset.target);
            #[cfg(target_os = "linux")]
            let is_atomic_publication = {
                let opened = match asset.placement {
                    AssetPlacement::Home | AssetPlacement::Harness => &home,
                    AssetPlacement::Workspace => &workspace,
                };
                opened
                    .write_new(&asset.target, &asset.content)
                    .map_err(|error| map_filesystem_error(error, &target))?
            };
            #[cfg(not(target_os = "linux"))]
            let is_atomic_publication = false;
            materialized.files.push(MaterializedAsset {
                path: target,
                placement: asset.placement,
                sha256: asset.sha256.clone(),
                is_atomic_publication,
            });
        }
        Ok(materialized)
    }

    fn ensure_manifest(&self, assets: &[ResolvedAsset]) -> Result<(), AssetError> {
        let mut targets = BTreeSet::new();
        let mut total = 0_usize;
        for asset in assets {
            asset.ensure_valid()?;
            if asset.placement == AssetPlacement::Harness {
                return Err(AssetError::UnsafePath(asset.target.clone().into()));
            }
            total =
                total
                    .checked_add(asset.content.len())
                    .ok_or(AssetError::CollectionTooLarge {
                        limit: self.max_total_bytes,
                    })?;
            if total > self.max_total_bytes {
                return Err(AssetError::CollectionTooLarge {
                    limit: self.max_total_bytes,
                });
            }
            let key = (asset.placement as u8, asset.target.clone());
            if !targets.insert(key) {
                return Err(AssetError::DuplicateTarget(asset.target.clone()));
            }
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn map_filesystem_error(error: orch_filesystem::FilesystemError, target: &Path) -> AssetError {
    match error {
        orch_filesystem::FilesystemError::Conflict => {
            AssetError::TargetExists(target.to_path_buf())
        }
        orch_filesystem::FilesystemError::Io(error) => {
            AssetError::io("write asset", target.to_path_buf(), error)
        }
        _ => AssetError::UnsafePath(target.to_path_buf()),
    }
}
