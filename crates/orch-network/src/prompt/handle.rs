use super::broker::{BrokerShared, PendingPrompt, WaiterOutcome};
use super::grants::PromptGrant;
use super::guard::{emit_resolved, lock_state};
use crate::NetworkError;
use gatehouse_wire::{ApprovalDecision, NetworkPromptOutcome, RequestId};
use std::sync::Arc;
use std::sync::atomic::Ordering;

/// Held by `ManagedSession` to mark startup readiness, deliver decisions, and shut down.
#[derive(Clone)]
pub struct NetworkPromptHandle {
    shared: Arc<BrokerShared>,
}

impl NetworkPromptHandle {
    pub(super) fn new(shared: Arc<BrokerShared>) -> Self {
        Self { shared }
    }

    pub fn mark_ready(&self) {
        self.shared.is_ready.store(true, Ordering::Release);
    }

    pub fn respond(
        &self,
        request_id: RequestId,
        decision: ApprovalDecision,
    ) -> Result<(), NetworkError> {
        let (key, mut entry) = {
            let mut state = lock_state(&self.shared.state);
            let Some(key) = state.by_request_id.remove(&request_id) else {
                return Err(NetworkError::PromptNotFound);
            };
            let Some(entry) = state.pending.remove(&key) else {
                return Err(NetworkError::PromptNotFound);
            };
            if decision == ApprovalDecision::AllowSession {
                let _ = state.grants.insert(key.clone());
            }
            (key, entry)
        };
        let outcome = match decision {
            ApprovalDecision::AllowOnce => {
                if let Some(primary) = entry.waiters.pop_front() {
                    let _ = primary.tx.send(WaiterOutcome::Granted(PromptGrant::Once));
                }
                for waiter in entry.waiters {
                    let _ = waiter.tx.send(WaiterOutcome::Reevaluate);
                }
                NetworkPromptOutcome::AllowOnce
            }
            ApprovalDecision::AllowSession => {
                for waiter in entry.waiters {
                    let _ = waiter.tx.send(WaiterOutcome::Granted(PromptGrant::Session));
                }
                NetworkPromptOutcome::AllowSession
            }
            ApprovalDecision::Deny => {
                for waiter in entry.waiters {
                    let _ = waiter.tx.send(WaiterOutcome::Denied);
                }
                NetworkPromptOutcome::Deny
            }
        };
        emit_resolved(
            entry.resolved_permit.take(),
            entry.request_id,
            entry.turn_id,
            &key,
            outcome,
        );
        Ok(())
    }

    pub fn shutdown(&self) {
        let entries: Vec<PendingPrompt> = {
            let mut state = lock_state(&self.shared.state);
            state.is_shutdown = true;
            state.grants.clear();
            state.by_request_id.clear();
            std::mem::take(&mut state.pending).into_values().collect()
        };
        for entry in entries {
            for waiter in entry.waiters {
                let _ = waiter.tx.send(WaiterOutcome::Denied);
            }
        }
    }
}
