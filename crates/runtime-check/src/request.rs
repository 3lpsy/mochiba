//! The bounded request forge-ci hands a bundle or image harness, and the cases it may name.
use std::collections::BTreeSet;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;

use crate::Outcome;

/// Every case this harness knows; a request names a non-empty subset, each once.
pub const CASES: [&str; 6] = ["health", "ui", "data", "layout", "postgres", "runtimes"];
const LIMIT: u64 = 16 * 1024;
const MAX_PATH_BYTES: usize = 4096;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub schema: u32,
    pub bundle_root: PathBuf,
    pub work_root: PathBuf,
    pub results_path: PathBuf,
    pub inventory: Vec<String>,
}

impl Request {
    pub fn read(path: &Path) -> Outcome<Self> {
        // Refuse symlinks: the request must be the regular file forge-ci wrote.
        let info = std::fs::symlink_metadata(path)
            .map_err(|e| format!("cannot inspect the request: {e}"))?;
        if !info.is_file() || info.len() > LIMIT {
            return Err("the request must be a regular file of at most 16 KiB".into());
        }
        let bytes = std::fs::read(path).map_err(|e| format!("cannot read the request: {e}"))?;
        let request: Self =
            serde_json::from_slice(&bytes).map_err(|e| format!("invalid request: {e}"))?;
        request.ensure_valid()?;
        Ok(request)
    }

    pub fn ensure_valid(&self) -> Outcome {
        let unique: BTreeSet<_> = self.inventory.iter().map(String::as_str).collect();
        if self.schema != 1
            || self.inventory.is_empty()
            || unique.len() != self.inventory.len()
            || !unique.iter().all(|case| CASES.contains(case))
        {
            return Err("the inventory must name known cases, each once".into());
        }
        for path in [&self.bundle_root, &self.work_root, &self.results_path] {
            let is_normal = path
                .components()
                .all(|part| matches!(part, Component::RootDir | Component::Normal(_)));
            if !path.is_absolute() || !is_normal || path.as_os_str().len() > MAX_PATH_BYTES {
                return Err("request paths must be absolute and normalized".into());
            }
        }
        if self.bundle_root.starts_with(&self.work_root)
            || self.work_root.starts_with(&self.bundle_root)
        {
            return Err("the bundle and work roots must be disjoint".into());
        }
        if self.results_path.parent() != Some(self.work_root.as_path()) {
            return Err("the results file must sit in the work root".into());
        }
        let work = std::fs::symlink_metadata(&self.work_root)
            .map_err(|e| format!("cannot inspect the work root: {e}"))?;
        if !work.is_dir()
            || work.uid() != nix::unistd::geteuid().as_raw()
            || work.mode() & 0o077 != 0
        {
            return Err("the work root must be a private directory this user owns".into());
        }
        Ok(())
    }

    /// The candidate: `bin/gatehouse` in a bundle, `/usr/local/bin/gatehouse` in an image whose
    /// bundle root is `/usr/local`.
    pub fn executable(&self) -> PathBuf {
        self.bundle_root.join("bin/gatehouse")
    }

    /// The unpacked image's root, when the bundle root is an image's `/usr/local`.
    pub fn image_root(&self) -> Option<&Path> {
        self.bundle_root
            .ends_with("usr/local")
            .then(|| self.bundle_root.parent()?.parent())
            .flatten()
    }

    /// The packaged web UI directory inside the unpacked image, when running in image mode.
    pub fn image_web_dir(&self) -> Option<PathBuf> {
        self.image_root()
            .map(|_| self.bundle_root.join("share/mochiba/web"))
    }
}
