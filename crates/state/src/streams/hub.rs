use super::{
    events::{AuthRevocationEvent, CatalogSignal, SessionSignal, TerminalSignal},
    limits::{StreamLimits, StreamPermit},
};
use crate::ServerError;
use gatehouse_wire::{ActorId, EgressTrafficEvent, RequestId, SessionId};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use tokio::sync::broadcast;

const SESSION_CHANNEL_CAPACITY: usize = 256;
const CATALOG_CHANNEL_CAPACITY: usize = 128;
const TERMINAL_CHANNEL_CAPACITY: usize = 256;
const REVOCATION_CHANNEL_CAPACITY: usize = 256;
const EGRESS_SESSION_CHANNEL_CAPACITY: usize = 512;
const EGRESS_GLOBAL_CHANNEL_CAPACITY: usize = 1024;

type ChannelMap<K, V> = Arc<Mutex<BTreeMap<K, broadcast::Sender<V>>>>;

/// Prunes an inactive channel map entry once its last receiver has dropped.
pub struct PruneGuard<K: Ord + Copy, V> {
    map: ChannelMap<K, V>,
    key: K,
}

impl<K: Ord + Copy, V> Drop for PruneGuard<K, V> {
    fn drop(&mut self) {
        let mut map = self
            .map
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if map
            .get(&self.key)
            .is_some_and(|sender| sender.receiver_count() == 0)
        {
            map.remove(&self.key);
        }
    }
}

pub struct StreamHub {
    limits: Arc<StreamLimits>,
    sessions: ChannelMap<SessionId, SessionSignal>,
    catalogs: ChannelMap<ActorId, CatalogSignal>,
    terminals: ChannelMap<RequestId, TerminalSignal>,
    egress_sessions: ChannelMap<SessionId, EgressTrafficEvent>,
    egress_global: broadcast::Sender<EgressTrafficEvent>,
    revocations: broadcast::Sender<AuthRevocationEvent>,
}

impl Default for StreamHub {
    fn default() -> Self {
        Self::new()
    }
}

impl StreamHub {
    pub fn new() -> Self {
        let (revocations, _) = broadcast::channel(REVOCATION_CHANNEL_CAPACITY);
        let (egress_global, _) = broadcast::channel(EGRESS_GLOBAL_CHANNEL_CAPACITY);
        Self {
            limits: Arc::default(),
            sessions: Arc::default(),
            catalogs: Arc::default(),
            terminals: Arc::default(),
            egress_sessions: Arc::default(),
            egress_global,
            revocations,
        }
    }

    pub fn acquire_permit(&self, actor_id: ActorId) -> Result<StreamPermit, ServerError> {
        StreamLimits::acquire(&self.limits, actor_id)
    }

    pub fn active_streams_global(&self) -> usize {
        self.limits.active_global()
    }

    pub fn active_streams_for_actor(&self, actor_id: ActorId) -> usize {
        self.limits.active_for_actor(actor_id)
    }

    pub fn subscribe_session(
        &self,
        session_id: SessionId,
    ) -> (
        broadcast::Receiver<SessionSignal>,
        PruneGuard<SessionId, SessionSignal>,
    ) {
        subscribe_channel(&self.sessions, session_id, SESSION_CHANNEL_CAPACITY)
    }

    pub fn publish_session(&self, session_id: SessionId, signal: SessionSignal) {
        publish_channel(&self.sessions, session_id, signal);
    }

    pub fn subscribe_catalog(
        &self,
        owner_id: ActorId,
    ) -> (
        broadcast::Receiver<CatalogSignal>,
        PruneGuard<ActorId, CatalogSignal>,
    ) {
        subscribe_channel(&self.catalogs, owner_id, CATALOG_CHANNEL_CAPACITY)
    }

    pub fn publish_catalog(&self, owner_id: ActorId, signal: CatalogSignal) {
        publish_channel(&self.catalogs, owner_id, signal);
    }

    pub fn subscribe_terminal(
        &self,
        terminal_id: RequestId,
    ) -> (
        broadcast::Receiver<TerminalSignal>,
        PruneGuard<RequestId, TerminalSignal>,
    ) {
        subscribe_channel(&self.terminals, terminal_id, TERMINAL_CHANNEL_CAPACITY)
    }

    pub fn publish_terminal(&self, terminal_id: RequestId, signal: TerminalSignal) {
        publish_channel(&self.terminals, terminal_id, signal);
    }

    pub fn subscribe_revocations(&self) -> broadcast::Receiver<AuthRevocationEvent> {
        self.revocations.subscribe()
    }

    pub fn publish_revocation(&self, event: AuthRevocationEvent) {
        let _ = self.revocations.send(event);
    }

    pub fn subscribe_egress_session(
        &self,
        session_id: SessionId,
    ) -> (
        broadcast::Receiver<EgressTrafficEvent>,
        PruneGuard<SessionId, EgressTrafficEvent>,
    ) {
        subscribe_channel(
            &self.egress_sessions,
            session_id,
            EGRESS_SESSION_CHANNEL_CAPACITY,
        )
    }

    pub fn subscribe_egress_global(&self) -> broadcast::Receiver<EgressTrafficEvent> {
        self.egress_global.subscribe()
    }

    pub fn publish_egress_event(&self, event: EgressTrafficEvent) {
        publish_channel(&self.egress_sessions, event.session_id, event.clone());
        let _ = self.egress_global.send(event);
    }

    pub fn active_session_channels(&self) -> usize {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }

    pub fn active_catalog_channels(&self) -> usize {
        self.catalogs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }

    pub fn active_terminal_channels(&self) -> usize {
        self.terminals
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }
}

fn subscribe_channel<K: Ord + Copy, V: Clone>(
    map: &ChannelMap<K, V>,
    key: K,
    capacity: usize,
) -> (broadcast::Receiver<V>, PruneGuard<K, V>) {
    let rx = {
        let mut locked = map
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let sender = locked
            .entry(key)
            .or_insert_with(|| broadcast::channel(capacity).0);
        sender.subscribe()
    };
    (
        rx,
        PruneGuard {
            map: Arc::clone(map),
            key,
        },
    )
}

fn publish_channel<K: Ord + Copy, V: Clone>(map: &ChannelMap<K, V>, key: K, signal: V) {
    let mut locked = map
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(sender) = locked.get(&key) else {
        return;
    };
    if sender.receiver_count() == 0 {
        locked.remove(&key);
        return;
    }
    let _ = sender.send(signal);
}
