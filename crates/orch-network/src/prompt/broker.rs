use super::grants::{PromptGrant, SessionGrantKey, SessionGrants};
use super::guard::{WaiterGuard, fail_waiters, lock_state, now_unix_ms};
use super::handle::NetworkPromptHandle;
use crate::NetworkError;
use gatehouse_wire::{HarnessEvent, NetworkPromptOutcome, RequestId, TurnId};
use std::collections::{BTreeMap, VecDeque};
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

const MAX_PENDING_PROMPTS: usize = 16;
const MAX_WAITERS_PER_PROMPT: usize = 16;
const MAX_PROMPT_ADDRESSES: usize = 16;

pub struct PromptBrokerConfig {
    pub policy_id: String,
    pub policy_revision: u64,
    pub policy_label: Option<String>,
    pub prompt_timeout: Duration,
    pub events: mpsc::Sender<HarnessEvent>,
    pub latest_turn: Arc<Mutex<Option<TurnId>>>,
}

pub(super) enum WaiterOutcome {
    Granted(PromptGrant),
    Denied,
    Reevaluate,
}

pub(super) struct PendingWaiter {
    pub(super) id: u64,
    pub(super) tx: oneshot::Sender<WaiterOutcome>,
}

pub(super) struct PendingPrompt {
    pub(super) request_id: RequestId,
    pub(super) turn_id: Option<TurnId>,
    pub(super) deadline: Instant,
    pub(super) waiters: VecDeque<PendingWaiter>,
    pub(super) resolved_permit: Option<mpsc::OwnedPermit<HarnessEvent>>,
}

pub(super) struct BrokerState {
    pub(super) is_shutdown: bool,
    pub(super) next_waiter_id: u64,
    pub(super) grants: SessionGrants,
    pub(super) pending: BTreeMap<SessionGrantKey, PendingPrompt>,
    pub(super) by_request_id: BTreeMap<RequestId, SessionGrantKey>,
}

pub(super) struct BrokerShared {
    pub(super) policy_id: String,
    pub(super) policy_revision: u64,
    pub(super) policy_label: Option<String>,
    pub(super) prompt_timeout: Duration,
    pub(super) events: mpsc::Sender<HarnessEvent>,
    pub(super) latest_turn: Arc<Mutex<Option<TurnId>>>,
    pub(super) is_ready: AtomicBool,
    pub(super) state: Mutex<BrokerState>,
}

/// Owned by the session proxy to coordinate interactive user approval prompts.
#[derive(Clone)]
pub struct NetworkPromptBroker {
    shared: Arc<BrokerShared>,
}

impl NetworkPromptBroker {
    pub fn new(config: PromptBrokerConfig) -> (Self, NetworkPromptHandle) {
        let shared = Arc::new(BrokerShared {
            policy_id: config.policy_id,
            policy_revision: config.policy_revision,
            policy_label: config.policy_label,
            prompt_timeout: config.prompt_timeout,
            events: config.events,
            latest_turn: config.latest_turn,
            is_ready: AtomicBool::new(false),
            state: Mutex::new(BrokerState {
                is_shutdown: false,
                next_waiter_id: 1,
                grants: SessionGrants::default(),
                pending: BTreeMap::new(),
                by_request_id: BTreeMap::new(),
            }),
        });
        (
            Self {
                shared: Arc::clone(&shared),
            },
            NetworkPromptHandle::new(shared),
        )
    }

    pub async fn request_access(
        &self,
        key: SessionGrantKey,
        resolved_addresses: &[IpAddr],
    ) -> Result<PromptGrant, NetworkError> {
        self.request_access_with_context(key, resolved_addresses, None, None, None)
            .await
    }

    /// Requests interactive access while attaching optional L7 method, sanitized path, and Git alias.
    pub async fn request_access_with_context(
        &self,
        key: SessionGrantKey,
        resolved_addresses: &[IpAddr],
        method: Option<String>,
        path: Option<String>,
        git_host_alias: Option<String>,
    ) -> Result<PromptGrant, NetworkError> {
        loop {
            // Fail closed before session publish so startup never deadlocks waiting on the UI.
            if !self.shared.is_ready.load(Ordering::Acquire) {
                return Err(NetworkError::Denied);
            }
            let registration = self.register_waiter(
                &key,
                resolved_addresses,
                method.as_deref(),
                path.as_deref(),
                git_host_alias.as_deref(),
            )?;
            let RegisteredWaiter::Pending {
                request_id,
                waiter_id,
                deadline,
                rx,
            } = registration
            else {
                return Ok(PromptGrant::Session);
            };
            let mut guard = WaiterGuard {
                shared: Arc::clone(&self.shared),
                key: key.clone(),
                request_id,
                waiter_id,
                armed: true,
            };
            match tokio::time::timeout_at(deadline, rx).await {
                Ok(Ok(WaiterOutcome::Granted(grant))) => {
                    guard.armed = false;
                    return Ok(grant);
                }
                Ok(Ok(WaiterOutcome::Denied) | Err(_)) => {
                    guard.armed = false;
                    return Err(NetworkError::Denied);
                }
                Ok(Ok(WaiterOutcome::Reevaluate)) => {
                    guard.armed = false;
                }
                Err(_) => {
                    guard.armed = false;
                    self.resolve_timeout(&key, request_id);
                    return Err(NetworkError::Timeout);
                }
            }
        }
    }

    fn register_waiter(
        &self,
        key: &SessionGrantKey,
        resolved_addresses: &[IpAddr],
        method: Option<&str>,
        path: Option<&str>,
        git_host_alias: Option<&str>,
    ) -> Result<RegisteredWaiter, NetworkError> {
        let mut state = lock_state(&self.shared.state);
        if state.is_shutdown {
            return Err(NetworkError::Denied);
        }
        if state.grants.is_allowed(key) {
            return Ok(RegisteredWaiter::AlreadyGranted);
        }
        let waiter_id = state.next_waiter_id;
        state.next_waiter_id = state.next_waiter_id.saturating_add(1);
        let (tx, rx) = oneshot::channel();
        if let Some(existing) = state.pending.get_mut(key) {
            if existing.waiters.len() >= MAX_WAITERS_PER_PROMPT {
                return Err(NetworkError::Capacity);
            }
            existing
                .waiters
                .push_back(PendingWaiter { id: waiter_id, tx });
            return Ok(RegisteredWaiter::Pending {
                request_id: existing.request_id,
                waiter_id,
                deadline: existing.deadline,
                rx,
            });
        }
        if state.pending.len() >= MAX_PENDING_PROMPTS {
            return Err(NetworkError::Capacity);
        }
        // Reserve two slots up front so the paired resolution event is guaranteed delivery.
        let requested_permit = self
            .shared
            .events
            .clone()
            .try_reserve_owned()
            .map_err(|_| NetworkError::Capacity)?;
        let resolved_permit = self
            .shared
            .events
            .clone()
            .try_reserve_owned()
            .map_err(|_| NetworkError::Capacity)?;
        let request_id = RequestId::new();
        let turn_id = *lock_state(&self.shared.latest_turn);
        let deadline = Instant::now() + self.shared.prompt_timeout;
        let expires_at_unix_ms = now_unix_ms().saturating_add(
            u64::try_from(self.shared.prompt_timeout.as_millis()).unwrap_or(u64::MAX),
        );
        let addresses = resolved_addresses
            .iter()
            .take(MAX_PROMPT_ADDRESSES)
            .map(ToString::to_string)
            .collect();
        requested_permit.send(HarnessEvent::NetworkPromptRequested {
            request_id,
            turn_id,
            host: key.host.clone(),
            port: key.port,
            protocol: key.protocol,
            resolved_addresses: addresses,
            policy_id: self.shared.policy_id.clone(),
            policy_revision: self.shared.policy_revision,
            policy_label: self.shared.policy_label.clone(),
            expires_at_unix_ms,
            method: method.map(ToOwned::to_owned),
            path: path.map(ToOwned::to_owned),
            git_host_alias: git_host_alias.map(ToOwned::to_owned),
        });
        let mut waiters = VecDeque::with_capacity(1);
        waiters.push_back(PendingWaiter { id: waiter_id, tx });
        state.pending.insert(
            key.clone(),
            PendingPrompt {
                request_id,
                turn_id,
                deadline,
                waiters,
                resolved_permit: Some(resolved_permit),
            },
        );
        state.by_request_id.insert(request_id, key.clone());
        Ok(RegisteredWaiter::Pending {
            request_id,
            waiter_id,
            deadline,
            rx,
        })
    }

    fn resolve_timeout(&self, key: &SessionGrantKey, request_id: RequestId) {
        let removed = {
            let mut state = lock_state(&self.shared.state);
            let is_match = state
                .pending
                .get(key)
                .is_some_and(|entry| entry.request_id == request_id);
            if !is_match {
                return;
            }
            state.by_request_id.remove(&request_id);
            state.pending.remove(key)
        };
        if let Some(entry) = removed {
            fail_waiters(entry, key, NetworkPromptOutcome::TimedOut);
        }
    }
}

enum RegisteredWaiter {
    AlreadyGranted,
    Pending {
        request_id: RequestId,
        waiter_id: u64,
        deadline: Instant,
        rx: oneshot::Receiver<WaiterOutcome>,
    },
}

#[async_trait::async_trait]
impl mochiba_egress_engine::PromptDecider for NetworkPromptBroker {
    async fn decide(
        &self,
        request: mochiba_egress_engine::PromptDecisionRequest,
    ) -> Result<NetworkPromptOutcome, mochiba_egress_engine::EgressError> {
        let addresses: Vec<IpAddr> = request
            .resolved_addresses
            .iter()
            .filter_map(|s| s.parse::<IpAddr>().ok())
            .collect();
        let key = SessionGrantKey {
            host: request.host,
            port: request.port,
            protocol: request.protocol,
        };
        match self
            .request_access_with_context(
                key,
                &addresses,
                request.method,
                request.path,
                request.git_host_alias,
            )
            .await
        {
            Ok(PromptGrant::Once) => Ok(NetworkPromptOutcome::AllowOnce),
            Ok(PromptGrant::Session | PromptGrant::Policy) => {
                Ok(NetworkPromptOutcome::AllowSession)
            }
            Err(NetworkError::Timeout) => Ok(NetworkPromptOutcome::TimedOut),
            Err(_) => Ok(NetworkPromptOutcome::Deny),
        }
    }
}
