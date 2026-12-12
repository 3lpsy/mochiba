use super::directory::CacheDirectory;
use crate::ServerError;
use gatehouse_wire::{ActorId, ProfileId, SessionId, WorkspaceGitArtifact};
use orch_workspace_git::{GitAcquirer, Snapshot};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
use tokio::sync::{Mutex, Semaphore};

pub struct Artifacts {
    pub origins: BTreeSet<String>,
    pub ssh_known_hosts_origins: BTreeSet<String>,
    pub acquirer: GitAcquirer,
    pub entries: Mutex<BTreeMap<SessionId, Entry>>,
    pub acquisition_slots: Semaphore,
    _directory: CacheDirectory,
}
pub struct Entry {
    pub actor: ActorId,
    pub profile: ProfileId,
    pub workspace: String,
    pub revision: u64,
    pub snapshot: Arc<Snapshot>,
    pub expires: u64,
    pub descriptor: Option<WorkspaceGitArtifact>,
    pub served_bytes: u64,
}
impl Artifacts {
    pub fn new(
        acquirer: GitAcquirer,
        origins: BTreeSet<String>,
        ssh_known_hosts_origins: BTreeSet<String>,
        directory: CacheDirectory,
    ) -> Self {
        Self {
            acquirer,
            origins,
            ssh_known_hosts_origins,
            entries: Mutex::default(),
            acquisition_slots: Semaphore::new(4),
            _directory: directory,
        }
    }

    pub async fn insert(
        self: &Arc<Self>,
        session: SessionId,
        entry: Entry,
    ) -> Result<(), ServerError> {
        let mut entries = self.entries.lock().await;
        entries.retain(|_, entry| entry.expires > crate::service::now());
        if entries.contains_key(&session) {
            return Err(ServerError::Conflict);
        }
        let total: u64 = entries
            .values()
            .map(|entry| entry.snapshot.manifest().bundle_bytes)
            .sum();
        if entries.len() >= 16 || total + entry.snapshot.manifest().bundle_bytes > 256 * 1024 * 1024
        {
            return Err(ServerError::Unavailable);
        }
        let expires = entry.expires;
        entries.insert(session, entry);
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(
                expires.saturating_sub(crate::service::now()),
            ))
            .await;
            if let Some(cache) = weak.upgrade() {
                let mut entries = cache.entries.lock().await;
                if entries
                    .get(&session)
                    .is_some_and(|entry| entry.expires == expires)
                {
                    entries.remove(&session);
                }
            }
        });
        Ok(())
    }
}
