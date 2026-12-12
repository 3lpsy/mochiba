use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::bwrap::{BwrapRuntimeConfig, DEFAULT_BWRAP_RO_BIND_PATHS};
use crate::env_parse::EnvReader;
use crate::partial_firecracker::normalize_absolute;
use crate::{ConfigArgs, ConfigError};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct PartialBwrapConfig {
    pub bwrap_bin: Option<PathBuf>,
    pub pasta_bin: Option<PathBuf>,
    pub state_dir: Option<PathBuf>,
    pub ro_bind_paths: Option<Vec<PathBuf>>,
    pub tmpfs_size_mib: Option<u32>,
    pub enable_netns_isolation: Option<bool>,
    pub enable_pasta: Option<bool>,
    pub max_memory_mib: Option<u64>,
    pub max_pids: Option<u32>,
}

impl PartialBwrapConfig {
    pub(crate) fn merge(&mut self, higher: Self) {
        if higher.bwrap_bin.is_some() {
            self.bwrap_bin = higher.bwrap_bin;
        }
        if higher.pasta_bin.is_some() {
            self.pasta_bin = higher.pasta_bin;
        }
        if higher.state_dir.is_some() {
            self.state_dir = higher.state_dir;
        }
        if higher.ro_bind_paths.is_some() {
            self.ro_bind_paths = higher.ro_bind_paths;
        }
        if higher.tmpfs_size_mib.is_some() {
            self.tmpfs_size_mib = higher.tmpfs_size_mib;
        }
        if higher.enable_netns_isolation.is_some() {
            self.enable_netns_isolation = higher.enable_netns_isolation;
        }
        if higher.enable_pasta.is_some() {
            self.enable_pasta = higher.enable_pasta;
        }
        if higher.max_memory_mib.is_some() {
            self.max_memory_mib = higher.max_memory_mib;
        }
        if higher.max_pids.is_some() {
            self.max_pids = higher.max_pids;
        }
    }

    pub(crate) fn absolutize_paths(&mut self, base: &Path) {
        if let Some(state_dir) = &mut self.state_dir {
            *state_dir = normalize_absolute(base, state_dir);
        }
    }

    pub(crate) fn from_env(reader: &EnvReader<'_>) -> Result<Self, ConfigError> {
        Ok(Self {
            bwrap_bin: reader.path("GATEHOUSE_ORCH_BWRAP_BIN")?,
            pasta_bin: reader.path("GATEHOUSE_ORCH_BWRAP_PASTA_BIN")?,
            state_dir: reader.path("GATEHOUSE_ORCH_BWRAP_STATE_DIR")?,
            ro_bind_paths: reader.paths("GATEHOUSE_ORCH_BWRAP_RO_BIND_PATHS")?,
            tmpfs_size_mib: reader.parse("GATEHOUSE_ORCH_BWRAP_TMPFS_SIZE_MIB")?,
            enable_netns_isolation: reader.parse("GATEHOUSE_ORCH_BWRAP_ENABLE_NETNS_ISOLATION")?,
            enable_pasta: reader.parse("GATEHOUSE_ORCH_BWRAP_ENABLE_PASTA")?,
            max_memory_mib: reader.parse("GATEHOUSE_ORCH_BWRAP_MAX_MEMORY_MIB")?,
            max_pids: reader.parse("GATEHOUSE_ORCH_BWRAP_MAX_PIDS")?,
        })
    }

    pub(crate) fn from_args(args: &ConfigArgs) -> Self {
        Self {
            bwrap_bin: args.bwrap_bin.clone(),
            pasta_bin: args.bwrap_pasta_bin.clone(),
            state_dir: args.bwrap_state_dir.clone(),
            ro_bind_paths: args.bwrap_ro_bind_paths.clone(),
            tmpfs_size_mib: args.bwrap_tmpfs_size_mib,
            enable_netns_isolation: args.bwrap_enable_netns_isolation,
            enable_pasta: args.bwrap_enable_pasta,
            max_memory_mib: args.bwrap_max_memory_mib,
            max_pids: args.bwrap_max_pids,
        }
    }

    pub(crate) fn resolve(self, data_dir: &Path) -> BwrapRuntimeConfig {
        BwrapRuntimeConfig {
            bwrap_bin: self.bwrap_bin.unwrap_or_else(|| PathBuf::from("bwrap")),
            pasta_bin: self.pasta_bin,
            state_dir: self.state_dir.unwrap_or_else(|| data_dir.join("bwrap")),
            ro_bind_paths: self.ro_bind_paths.unwrap_or_else(|| {
                DEFAULT_BWRAP_RO_BIND_PATHS
                    .iter()
                    .map(PathBuf::from)
                    .collect()
            }),
            tmpfs_size_mib: self.tmpfs_size_mib.unwrap_or(64),
            is_netns_isolation_enabled: self.enable_netns_isolation.unwrap_or(true),
            is_pasta_enabled: self.enable_pasta.unwrap_or(false),
            max_memory_mib: self.max_memory_mib,
            max_pids: self.max_pids,
        }
    }
}
