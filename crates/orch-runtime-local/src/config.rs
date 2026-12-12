use std::collections::BTreeSet;

use orch_runtime::{RuntimeError, RuntimeIdentity};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalBackendConfig {
    pub is_current_identity_allowed: bool,
    pub is_root_allowed: bool,
    pub allowed_uids: BTreeSet<u32>,
    pub allowed_gids: BTreeSet<u32>,
}

impl Default for LocalBackendConfig {
    fn default() -> Self {
        Self {
            is_current_identity_allowed: true,
            is_root_allowed: false,
            allowed_uids: BTreeSet::new(),
            allowed_gids: BTreeSet::new(),
        }
    }
}

impl LocalBackendConfig {
    pub(crate) fn ensure_identity_allowed(
        &self,
        identity: &RuntimeIdentity,
    ) -> Result<(), RuntimeError> {
        match identity {
            RuntimeIdentity::Current if !self.is_current_identity_allowed => Err(
                RuntimeError::invalid("identity", "the daemon identity is not allowed"),
            ),
            RuntimeIdentity::Current if !self.is_root_allowed && is_current_root() => Err(
                RuntimeError::invalid("identity", "running harnesses as root is disabled"),
            ),
            RuntimeIdentity::Current => Ok(()),
            RuntimeIdentity::Unix {
                uid,
                gid,
                supplementary_groups,
            } => {
                if !self.is_root_allowed
                    && (*uid == 0 || *gid == 0 || supplementary_groups.contains(&0))
                {
                    return Err(RuntimeError::invalid(
                        "identity",
                        "root identities and groups are disabled",
                    ));
                }
                if !self.allowed_uids.contains(uid) {
                    return Err(RuntimeError::invalid(
                        "identity.uid",
                        "UID is not in the local backend allowlist",
                    ));
                }
                if !self.allowed_gids.contains(gid)
                    || supplementary_groups
                        .iter()
                        .any(|group| !self.allowed_gids.contains(group))
                {
                    return Err(RuntimeError::invalid(
                        "identity.gid",
                        "GID is not in the local backend allowlist",
                    ));
                }
                Ok(())
            }
        }
    }
}

#[cfg(unix)]
fn is_current_root() -> bool {
    nix::unistd::geteuid().is_root()
        || nix::unistd::getegid().as_raw() == 0
        || nix::unistd::getgroups().map_or(true, |groups| {
            groups.iter().any(|group| group.as_raw() == 0)
        })
}

#[cfg(not(unix))]
fn is_current_root() -> bool {
    false
}
