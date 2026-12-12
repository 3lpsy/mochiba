use gatehouse_store::{Change, Store};
use gatehouse_wire::{EgressTrafficDecision, EgressTrafficEvent, SessionId};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use uuid::Uuid;

pub const SESSION_TRAFFIC_RING_CAPACITY: usize = 2_000;
pub const GLOBAL_TRAFFIC_RING_CAPACITY: usize = 4_000;
const MAX_TRACKED_SESSIONS: usize = 512;

#[derive(Default)]
struct RingState {
    sessions: BTreeMap<SessionId, VecDeque<(u64, EgressTrafficEvent)>>,
    session_order: VecDeque<SessionId>,
    session_machines: BTreeMap<SessionId, String>,
    global: VecDeque<(u64, EgressTrafficEvent)>,
}

/// Bounded in-memory traffic telemetry rings for per-session and global SSE catch-up.
pub struct EgressTrafficRing {
    instance_id: String,
    next_seq: AtomicU64,
    state: Mutex<RingState>,
}

impl Default for EgressTrafficRing {
    fn default() -> Self {
        Self::new()
    }
}

impl EgressTrafficRing {
    pub fn new() -> Self {
        Self {
            instance_id: Uuid::now_v7().simple().to_string(),
            next_seq: AtomicU64::new(1),
            state: Mutex::new(RingState::default()),
        }
    }

    /// Associates a `session_id` with its `machine_id` to avoid per-event store reads in global SSE.
    pub fn register_session_machine(&self, session_id: SessionId, machine_id: String) {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .session_machines
            .insert(session_id, machine_id);
    }

    pub fn session_machine(&self, session_id: SessionId) -> Option<String> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .session_machines
            .get(&session_id)
            .cloned()
    }

    /// Stamps an instance-scoped `event_id`, strips any query string from `path`, and stores.
    pub fn record(&self, mut event: EgressTrafficEvent) -> EgressTrafficEvent {
        if let Some(path) = &mut event.path
            && let Some(idx) = path.find('?')
        {
            path.truncate(idx);
        }
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        event.event_id = format!("{}-{seq}", self.instance_id);

        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !guard.sessions.contains_key(&event.session_id) {
            if guard.sessions.len() >= MAX_TRACKED_SESSIONS
                && let Some(evicted) = guard.session_order.pop_front()
            {
                guard.sessions.remove(&evicted);
                guard.session_machines.remove(&evicted);
            }
            guard.session_order.push_back(event.session_id);
        }
        let session_buf = guard.sessions.entry(event.session_id).or_default();
        if session_buf.len() >= SESSION_TRAFFIC_RING_CAPACITY {
            session_buf.pop_front();
        }
        session_buf.push_back((seq, event.clone()));

        if guard.global.len() >= GLOBAL_TRAFFIC_RING_CAPACITY {
            guard.global.pop_front();
        }
        guard.global.push_back((seq, event.clone()));
        event
    }

    /// Parses an SSE cursor; cursors from a prior server instance or ahead of `max_seq` reset to None.
    pub fn parse_cursor(&self, after_event_id: Option<&str>) -> Option<u64> {
        let raw = after_event_id?.trim();
        if raw.is_empty() {
            return None;
        }
        let max_seq = self.next_seq.load(Ordering::Relaxed).saturating_sub(1);
        let parsed = if let Some((inst, seq_str)) = raw.split_once('-') {
            if inst != self.instance_id {
                return None;
            }
            seq_str.parse::<u64>().ok()?
        } else {
            raw.parse::<u64>().ok()?
        };
        (parsed <= max_seq).then_some(parsed)
    }

    pub fn event_seq(&self, event_id: &str) -> Option<u64> {
        if let Some((inst, seq_str)) = event_id.split_once('-') {
            (inst == self.instance_id)
                .then(|| seq_str.parse::<u64>().ok())
                .flatten()
        } else {
            event_id.parse::<u64>().ok()
        }
    }

    pub fn session_after(
        &self,
        session_id: SessionId,
        after_event_id: Option<&str>,
    ) -> Vec<EgressTrafficEvent> {
        let after = self.parse_cursor(after_event_id);
        let guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(buf) = guard.sessions.get(&session_id) else {
            return Vec::new();
        };
        buf.iter()
            .filter(|(seq, _)| after.is_none_or(|cursor| *seq > cursor))
            .map(|(_, event)| event.clone())
            .collect()
    }

    pub fn global_after(&self, after_event_id: Option<&str>) -> Vec<EgressTrafficEvent> {
        let after = self.parse_cursor(after_event_id);
        let guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .global
            .iter()
            .filter(|(seq, _)| after.is_none_or(|cursor| *seq > cursor))
            .map(|(_, event)| event.clone())
            .collect()
    }

    pub fn remove_session(&self, session_id: SessionId) {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.sessions.remove(&session_id);
        guard.session_machines.remove(&session_id);
        guard.session_order.retain(|id| *id != session_id);
    }

    pub fn is_audit_worthy(decision: EgressTrafficDecision) -> bool {
        matches!(
            decision,
            EgressTrafficDecision::Denied
                | EgressTrafficDecision::PlaceholderLeakBlocked
                | EgressTrafficDecision::GitSshDenied
        )
    }

    /// Persists security-relevant denials and leak blocks into durable `egress_audit` documents.
    pub async fn persist_audit_if_needed(&self, store: &Store, event: &EgressTrafficEvent) {
        if !Self::is_audit_worthy(event.decision) {
            return;
        }
        let Ok(value) = serde_json::to_value(event) else {
            return;
        };
        let id = format!("{}-{}", event.session_id, event.event_id);
        if let Err(error) = store
            .apply(vec![Change {
                kind: "egress_audit".into(),
                id,
                expected_revision: None,
                value: Some(value),
            }])
            .await
        {
            tracing::warn!(%error, session_id = %event.session_id, "failed to persist egress audit");
        }
    }
}
