//! Pending approval/input/network request state with single-flight idempotent command dispatch.

use std::collections::{BTreeMap, BTreeSet};

use dioxus::prelude::{Signal, WritableExt};
use gatehouse_wire::{
    ActorId, CommandEnvelope, CommandId, EventEnvelope, HarnessCommand, HarnessEvent, RequestId,
    ServiceProtocol, SessionId, SessionStatus,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RequestKind {
    ToolApproval {
        summary: String,
        details: String,
    },
    UserInput {
        prompt: String,
    },
    NetworkAccess {
        host: String,
        port: u16,
        protocol: ServiceProtocol,
        resolved_addresses: Vec<String>,
        policy_id: String,
        policy_revision: u64,
        policy_label: Option<String>,
        expires_at_unix_ms: u64,
        method: Option<String>,
        path: Option<String>,
        git_host_alias: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub id: RequestId,
    pub kind: RequestKind,
}

#[derive(Clone, PartialEq, Default)]
pub struct Requests {
    pub sessions: BTreeMap<SessionId, Vec<Request>>,
    pub responses: BTreeMap<(SessionId, RequestId), String>,
    commands: BTreeMap<(SessionId, RequestId), CommandEnvelope>,
    in_flight: BTreeSet<(SessionId, RequestId)>,
}

impl Requests {
    /// Returns the first pending request ID for `session` that has not yet been answered.
    pub fn first_unanswered(&self, session: SessionId) -> Option<RequestId> {
        self.first_unanswered_request(session).map(|req| req.id)
    }

    /// Returns the first pending request for `session` that has not yet been answered.
    pub fn first_unanswered_request(&self, session: SessionId) -> Option<Request> {
        self.sessions
            .get(&session)?
            .iter()
            .find(|req| !self.responses.contains_key(&(session, req.id)))
            .cloned()
    }

    /// Returns true when a command for `(session, request_id)` is currently in-flight.
    pub fn is_in_flight(&self, session: SessionId, request_id: RequestId) -> bool {
        self.in_flight.contains(&(session, request_id))
    }

    /// Atomically reserves single-flight dispatch and reuses an idempotent `CommandId` on retry.
    pub fn try_begin_request(
        &mut self,
        session: SessionId,
        request_id: RequestId,
        actor: ActorId,
        command: HarnessCommand,
    ) -> Option<CommandEnvelope> {
        let key = (session, request_id);
        if self.responses.contains_key(&key) || self.in_flight.contains(&key) {
            return None;
        }
        self.in_flight.insert(key);
        let envelope = if let Some(existing) = self
            .commands
            .get(&key)
            .filter(|envelope| envelope.command == command)
        {
            existing.clone()
        } else {
            let envelope = CommandEnvelope {
                command_id: CommandId::new(),
                actor_id: actor,
                session_id: session,
                command,
            };
            self.commands.insert(key, envelope.clone());
            envelope
        };
        Some(envelope)
    }

    /// Releases single-flight lock and records the queued response label on success.
    pub fn finish_request(
        &mut self,
        session: SessionId,
        request_id: RequestId,
        label: Option<String>,
    ) {
        let key = (session, request_id);
        self.in_flight.remove(&key);
        if let Some(label) = label {
            self.responses.insert(key, label);
        }
    }
}

/// Runs `on_cancel` on drop unless `disarm()` is called after normal completion.
pub struct CancelGuard<F: FnOnce()> {
    on_cancel: Option<F>,
}

impl<F: FnOnce()> CancelGuard<F> {
    pub fn new(on_cancel: F) -> Self {
        Self {
            on_cancel: Some(on_cancel),
        }
    }

    pub fn disarm(mut self) {
        self.on_cancel = None;
    }
}

impl<F: FnOnce()> Drop for CancelGuard<F> {
    fn drop(&mut self) {
        if let Some(cleanup) = self.on_cancel.take() {
            cleanup();
        }
    }
}

/// Releases `(session, request_id)` from `Requests::in_flight` if a spawned task is cancelled.
pub fn in_flight_guard(
    mut state: Signal<Requests>,
    session: SessionId,
    request_id: RequestId,
) -> CancelGuard<impl FnOnce()> {
    CancelGuard::new(move || {
        // Ignore if the parent scope was already torn down on full app unmount.
        if let Ok(mut guard) = state.try_write() {
            guard.finish_request(session, request_id, None);
        }
    })
}

pub fn pending(events: &[EventEnvelope]) -> Vec<Request> {
    events
        .iter()
        .filter_map(|envelope| {
            let (id, turn, kind, is_network) = match &envelope.event {
                HarnessEvent::ApprovalRequested {
                    request_id,
                    turn_id,
                    summary,
                    details,
                } => (
                    *request_id,
                    *turn_id,
                    RequestKind::ToolApproval {
                        summary: summary.clone(),
                        details: serde_json::to_string_pretty(details).unwrap_or_default(),
                    },
                    false,
                ),
                HarnessEvent::UserInputRequested {
                    request_id,
                    turn_id,
                    prompt,
                } => (
                    *request_id,
                    *turn_id,
                    RequestKind::UserInput {
                        prompt: prompt.clone(),
                    },
                    false,
                ),
                HarnessEvent::NetworkPromptRequested {
                    request_id,
                    turn_id,
                    host,
                    port,
                    protocol,
                    resolved_addresses,
                    policy_id,
                    policy_revision,
                    policy_label,
                    expires_at_unix_ms,
                    method,
                    path,
                    git_host_alias,
                } => (
                    *request_id,
                    *turn_id,
                    RequestKind::NetworkAccess {
                        host: host.clone(),
                        port: *port,
                        protocol: *protocol,
                        resolved_addresses: resolved_addresses.clone(),
                        policy_id: policy_id.clone(),
                        policy_revision: *policy_revision,
                        policy_label: policy_label.clone(),
                        expires_at_unix_ms: *expires_at_unix_ms,
                        method: method.clone(),
                        path: path.clone(),
                        git_host_alias: git_host_alias.clone(),
                    },
                    true,
                ),
                _ => return None,
            };
            let is_finished = events.iter().any(|later| {
                later.sequence > envelope.sequence
                    && match &later.event {
                        HarnessEvent::NetworkPromptResolved { request_id, .. } if is_network => {
                            *request_id == id
                        }
                        HarnessEvent::TurnCompleted { turn_id, .. } if !is_network => {
                            turn.is_none() || turn == Some(*turn_id)
                        }
                        HarnessEvent::Status {
                            status: SessionStatus::Completed | SessionStatus::Failed,
                        } => true,
                        _ => false,
                    }
            });
            (!is_finished).then_some(Request { id, kind })
        })
        .collect()
}
