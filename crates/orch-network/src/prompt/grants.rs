use gatehouse_wire::ServiceProtocol;
use std::collections::BTreeSet;

pub(crate) const MAX_SESSION_GRANTS: usize = 256;

/// Canonical destination key for session-scoped interactive grants and coalesced prompts.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SessionGrantKey {
    pub host: String,
    pub port: u16,
    pub protocol: ServiceProtocol,
}

/// Authorization mode granted to an individual proxied request or tunnel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptGrant {
    Policy,
    Once,
    Session,
}

#[derive(Default)]
pub(super) struct SessionGrants {
    entries: BTreeSet<SessionGrantKey>,
}

impl SessionGrants {
    pub(super) fn is_allowed(&self, key: &SessionGrantKey) -> bool {
        self.entries.contains(key)
    }

    pub(super) fn insert(&mut self, key: SessionGrantKey) -> bool {
        if self.entries.contains(&key) {
            return true;
        }
        if self.entries.len() >= MAX_SESSION_GRANTS {
            return false;
        }
        self.entries.insert(key);
        true
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
    }
}
