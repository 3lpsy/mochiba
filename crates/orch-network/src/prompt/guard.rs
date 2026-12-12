use super::broker::{BrokerShared, PendingPrompt};
use super::grants::SessionGrantKey;
use gatehouse_wire::{HarnessEvent, NetworkPromptOutcome, RequestId, TurnId};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;

pub(super) struct WaiterGuard {
    pub(super) shared: Arc<BrokerShared>,
    pub(super) key: SessionGrantKey,
    pub(super) request_id: RequestId,
    pub(super) waiter_id: u64,
    pub(super) armed: bool,
}

impl Drop for WaiterGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let orphaned = {
            let mut state = lock_state(&self.shared.state);
            let Some(entry) = state.pending.get_mut(&self.key) else {
                return;
            };
            if entry.request_id != self.request_id {
                return;
            }
            entry.waiters.retain(|waiter| waiter.id != self.waiter_id);
            if entry.waiters.is_empty() {
                state.by_request_id.remove(&self.request_id);
                state.pending.remove(&self.key)
            } else {
                None
            }
        };
        if let Some(mut entry) = orphaned {
            emit_resolved(
                entry.resolved_permit.take(),
                entry.request_id,
                entry.turn_id,
                &self.key,
                NetworkPromptOutcome::Deny,
            );
        }
    }
}

pub(super) fn emit_resolved(
    permit: Option<mpsc::OwnedPermit<HarnessEvent>>,
    request_id: RequestId,
    turn_id: Option<TurnId>,
    key: &SessionGrantKey,
    decision: NetworkPromptOutcome,
) {
    // Use the pre-reserved permit so resolution events are never dropped under backpressure.
    let Some(permit) = permit else {
        return;
    };
    permit.send(HarnessEvent::NetworkPromptResolved {
        request_id,
        turn_id,
        host: key.host.clone(),
        port: key.port,
        protocol: key.protocol,
        decision,
    });
}

pub(super) fn fail_waiters(
    entry: PendingPrompt,
    key: &SessionGrantKey,
    decision: NetworkPromptOutcome,
) {
    let mut entry = entry;
    for waiter in entry.waiters {
        let _ = waiter.tx.send(super::broker::WaiterOutcome::Denied);
    }
    emit_resolved(
        entry.resolved_permit.take(),
        entry.request_id,
        entry.turn_id,
        key,
        decision,
    );
}

pub(super) fn lock_state<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(1, |duration| {
            u64::try_from(duration.as_millis())
                .unwrap_or(u64::MAX)
                .max(1)
        })
}
