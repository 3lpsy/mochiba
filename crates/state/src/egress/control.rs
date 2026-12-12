use gatehouse_wire::{EgressRule, SessionId};
use orch_control::ServerMessage;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::Mutex,
};
use tokio::sync::mpsc;

const MACHINE_CONTROL_CAPACITY: usize = 128;
const MAX_PENDING_REVOCATIONS_PER_MACHINE: usize = 256;

/// Push control frames delivered over active Tier 1 orchestrator `Connect` streams.
#[derive(Debug, Clone)]
pub enum EgressControlMessage {
    RevokeSessionCredentials {
        session_id: SessionId,
        credential_ids: Vec<String>,
    },
    SessionNetworkDelta {
        session_id: SessionId,
        rule: Box<EgressRule>,
    },
}

impl EgressControlMessage {
    pub fn into_server_message(self) -> ServerMessage {
        match self {
            Self::RevokeSessionCredentials {
                session_id,
                credential_ids,
            } => ServerMessage::RevokeSessionCredentials {
                session_id,
                credential_ids,
            },
            Self::SessionNetworkDelta { session_id, rule } => ServerMessage::SessionNetworkDelta {
                session_id,
                rule: *rule,
            },
        }
    }
}

/// Decoupled per-machine push hub allowing `sessions`/`networking` to signal `gateway` streams.
#[derive(Default)]
pub struct EgressControlHub {
    channels: Mutex<BTreeMap<String, mpsc::Sender<EgressControlMessage>>>,
    pending_revocations: Mutex<BTreeMap<String, VecDeque<EgressControlMessage>>>,
}

impl EgressControlHub {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers an active `Connect` stream receiver and replays any queued revocations.
    pub fn subscribe(&self, machine_id: &str) -> mpsc::Receiver<EgressControlMessage> {
        let (tx, rx) = mpsc::channel(MACHINE_CONTROL_CAPACITY);
        let pending = self
            .pending_revocations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(machine_id);
        if let Some(mut queue) = pending {
            while let Some(msg) = queue.pop_front() {
                if tx.try_send(msg.clone()).is_err() {
                    queue.push_front(msg);
                    self.pending_revocations
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .insert(machine_id.to_owned(), queue);
                    break;
                }
            }
        }
        self.channels
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(machine_id.to_owned(), tx);
        rx
    }

    /// Removes the machine's push channel if no receiver remains.
    pub fn unsubscribe(&self, machine_id: &str) {
        let mut guard = self
            .channels
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.get(machine_id).is_some_and(mpsc::Sender::is_closed) {
            guard.remove(machine_id);
        }
    }

    /// Best-effort non-blocking enqueue onto an active machine's `Connect` stream.
    pub fn send(&self, machine_id: &str, message: EgressControlMessage) -> bool {
        let sender = {
            let guard = self
                .channels
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.get(machine_id).cloned()
        };
        let Some(sender) = sender else {
            return false;
        };
        if sender.try_send(message).is_ok() {
            return true;
        }
        if sender.is_closed() {
            self.unsubscribe(machine_id);
        }
        false
    }

    /// Sends a revocation immediately if connected, otherwise queues it for worker reconnect replay.
    pub fn send_or_queue_revocation(&self, machine_id: &str, message: EgressControlMessage) {
        if self.send(machine_id, message.clone()) {
            return;
        }
        let mut pending = self
            .pending_revocations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let queue = pending.entry(machine_id.to_owned()).or_default();
        if queue.len() >= MAX_PENDING_REVOCATIONS_PER_MACHINE {
            queue.pop_front();
        }
        queue.push_back(message);
    }
}
