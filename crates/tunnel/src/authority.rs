use crate::{RelayError, RelayGrant, RelayScope};
use gatehouse_wire::{ActorId, EnsureValid, RequestId, SessionId};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, watch},
    time::Instant,
};

const MAX_ACTIVE_GRANTS: usize = 1024;
const MAX_REVOKED_GRANTS: usize = 4096;

struct Installed {
    grant: RelayGrant,
    deadline: Instant,
    revoked: watch::Sender<bool>,
    connections: Arc<Semaphore>,
}

#[derive(Default)]
struct GrantStore {
    grants: BTreeMap<RequestId, Arc<Installed>>,
    revoked: BTreeMap<RequestId, Instant>,
}

impl GrantStore {
    fn prune(&mut self, now: Instant) {
        self.grants.retain(|_, existing| existing.deadline > now);
        self.revoked.retain(|_, deadline| *deadline > now);
    }

    fn record_revoked(&mut self, id: RequestId, deadline: Instant, now: Instant) {
        self.revoked.retain(|_, existing| *existing > now);
        if deadline <= now {
            return;
        }
        if self.revoked.len() >= MAX_REVOKED_GRANTS
            && !self.revoked.contains_key(&id)
            && let Some(oldest) = self
                .revoked
                .iter()
                .min_by_key(|(_, existing)| **existing)
                .map(|(key, _)| *key)
        {
            self.revoked.remove(&oldest);
        }
        self.revoked.insert(id, deadline);
    }
}

/// Only a trusted controller installs grants after checking current access and endpoint policy.
pub struct RelayAuthority {
    controller: ActorId,
    store: Mutex<GrantStore>,
    connections: Arc<Semaphore>,
}

pub struct RelayPermit {
    pub(crate) deadline: Instant,
    pub(crate) revoked: watch::Receiver<bool>,
    pub(crate) limits: crate::RelayLimits,
    _global: OwnedSemaphorePermit,
    _grant: OwnedSemaphorePermit,
}

impl RelayAuthority {
    pub fn new(controller: ActorId, capacity: usize) -> Result<Self, RelayError> {
        controller
            .ensure_valid()
            .map_err(|_| RelayError::Invalid("controller"))?;
        if !(1..=256).contains(&capacity) {
            return Err(RelayError::Invalid("capacity"));
        }
        Ok(Self {
            controller,
            store: Mutex::new(GrantStore::default()),
            connections: Arc::new(Semaphore::new(capacity)),
        })
    }

    fn lock_store(&self) -> MutexGuard<'_, GrantStore> {
        self.store
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn install(&self, controller: ActorId, grant: RelayGrant) -> Result<(), RelayError> {
        if controller != self.controller {
            return Err(RelayError::Denied);
        }
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| RelayError::Expired)?
            .as_millis();
        let ttl = grant.ensure_valid(u64::try_from(now_ms).map_err(|_| RelayError::Expired)?)?;
        let now = Instant::now();
        let deadline = now + Duration::from_millis(ttl);
        let mut store = self.lock_store();
        store.prune(now);
        if store.revoked.contains_key(&grant.id) {
            return Ok(());
        }
        if let Some(existing) = store.grants.get(&grant.id) {
            return if existing.grant == grant {
                Ok(())
            } else {
                Err(RelayError::Denied)
            };
        }
        if store.grants.len() >= MAX_ACTIVE_GRANTS {
            return Err(RelayError::Capacity);
        }
        let (revoked, _) = watch::channel(false);
        store.grants.insert(
            grant.id,
            Arc::new(Installed {
                connections: Arc::new(Semaphore::new(usize::from(grant.limits.max_connections))),
                grant,
                deadline,
                revoked,
            }),
        );
        Ok(())
    }

    /// The expected binding comes from the authenticated peer and current authorized assignment.
    pub fn acquire(&self, id: RequestId, expected: &RelayScope) -> Result<RelayPermit, RelayError> {
        let now = Instant::now();
        let store = self.lock_store();
        if store
            .revoked
            .get(&id)
            .is_some_and(|deadline| *deadline > now)
        {
            return Err(RelayError::Revoked);
        }
        let grant = store.grants.get(&id).ok_or(RelayError::Denied)?;
        if grant.grant.scope != *expected {
            return Err(RelayError::Denied);
        }
        if grant.deadline <= now {
            return Err(RelayError::Expired);
        }
        if *grant.revoked.borrow() {
            return Err(RelayError::Revoked);
        }
        let global = self
            .connections
            .clone()
            .try_acquire_owned()
            .map_err(|_| RelayError::Capacity)?;
        let permit = grant
            .connections
            .clone()
            .try_acquire_owned()
            .map_err(|_| RelayError::Capacity)?;
        Ok(RelayPermit {
            deadline: grant.deadline,
            revoked: grant.revoked.subscribe(),
            limits: grant.grant.limits,
            _global: global,
            _grant: permit,
        })
    }

    pub fn revoke(&self, controller: ActorId, id: RequestId) -> Result<(), RelayError> {
        if controller != self.controller {
            return Err(RelayError::Denied);
        }
        let now = Instant::now();
        let mut store = self.lock_store();
        if let Some(grant) = store.grants.remove(&id) {
            grant.revoked.send_replace(true);
            store.record_revoked(id, grant.deadline, now);
        }
        Ok(())
    }

    /// Synchronously revokes every grant bound to `session_id` so Drop and teardown hooks fire immediately.
    pub fn revoke_session(
        &self,
        controller: ActorId,
        session_id: SessionId,
    ) -> Result<(), RelayError> {
        if controller != self.controller {
            return Err(RelayError::Denied);
        }
        let now = Instant::now();
        let mut store = self.lock_store();
        let ids: Vec<RequestId> = store
            .grants
            .iter()
            .filter(|(_, installed)| installed.grant.scope.purpose.session_id() == Some(session_id))
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            if let Some(installed) = store.grants.remove(&id) {
                installed.revoked.send_replace(true);
                store.record_revoked(id, installed.deadline, now);
            }
        }
        Ok(())
    }
}
