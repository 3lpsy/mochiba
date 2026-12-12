use crate::{Gatehouse, SessionRecord, streams::SessionSignal};
use gatehouse_wire::{
    EventEnvelope, HarnessEvent, NetworkPromptOutcome, RequestId, ServiceProtocol, SessionId,
};
use mochiba_egress_engine::{EgressError, PromptDecider, PromptDecisionRequest};
use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    pin::Pin,
    sync::Mutex,
    time::Duration,
};
use tokio::sync::oneshot;

/// Metadata retained for an in-flight Tier 2 interactive egress prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingPromptMeta {
    pub request_id: RequestId,
    pub session_id: SessionId,
    pub host: String,
    pub port: u16,
    pub protocol: ServiceProtocol,
}

struct PendingPrompt {
    meta: PendingPromptMeta,
    tx: oneshot::Sender<NetworkPromptOutcome>,
}

type SessionGrantKey = (String, u16, ServiceProtocol);

/// Coordinates interactive `Prompt` rules and `AllowSession` grants directly inside Gatehouse.
#[derive(Default)]
pub struct GatehousePromptBroker {
    pending: Mutex<BTreeMap<(SessionId, RequestId), PendingPrompt>>,
    grants: Mutex<BTreeMap<SessionId, BTreeSet<SessionGrantKey>>>,
}

impl GatehousePromptBroker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_session_granted(
        &self,
        session_id: SessionId,
        host: &str,
        port: u16,
        protocol: ServiceProtocol,
    ) -> bool {
        self.grants
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&session_id)
            .is_some_and(|set| set.contains(&(host.to_ascii_lowercase(), port, protocol)))
    }

    pub fn record_session_grant(
        &self,
        session_id: SessionId,
        host: &str,
        port: u16,
        protocol: ServiceProtocol,
    ) {
        self.grants
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(session_id)
            .or_default()
            .insert((host.to_ascii_lowercase(), port, protocol));
    }

    pub fn register_pending(
        &self,
        meta: PendingPromptMeta,
    ) -> oneshot::Receiver<NetworkPromptOutcome> {
        let (tx, rx) = oneshot::channel();
        let key = (meta.session_id, meta.request_id);
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(key, PendingPrompt { meta, tx });
        rx
    }

    pub fn is_pending(&self, session_id: SessionId, request_id: RequestId) -> bool {
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(&(session_id, request_id))
    }

    pub fn peek_pending(
        &self,
        session_id: SessionId,
        request_id: RequestId,
    ) -> Option<PendingPromptMeta> {
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&(session_id, request_id))
            .map(|p| p.meta.clone())
    }

    pub fn resolve_prompt(
        &self,
        session_id: SessionId,
        request_id: RequestId,
        outcome: NetworkPromptOutcome,
    ) -> Option<PendingPromptMeta> {
        let entry = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&(session_id, request_id))?;
        if outcome == NetworkPromptOutcome::AllowSession {
            self.record_session_grant(
                session_id,
                &entry.meta.host,
                entry.meta.port,
                entry.meta.protocol,
            );
        }
        let _ = entry.tx.send(outcome);
        Some(entry.meta)
    }

    pub fn remove_pending(&self, session_id: SessionId, request_id: RequestId) {
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&(session_id, request_id));
    }

    pub fn cancel_session(&self, session_id: SessionId) {
        self.grants
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&session_id);
        let to_cancel: Vec<PendingPrompt> = {
            let mut guard = self
                .pending
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let keys: Vec<_> = guard
                .keys()
                .filter(|(sid, _)| *sid == session_id)
                .copied()
                .collect();
            keys.into_iter().filter_map(|k| guard.remove(&k)).collect()
        };
        for pending in to_cancel {
            let _ = pending.tx.send(NetworkPromptOutcome::Deny);
        }
    }
}

/// `PromptDecider` implementation backed by `GatehousePromptBroker`, `Store`, and `StreamHub`.
pub struct GatehousePromptDecider {
    server: Gatehouse,
    timeout: Duration,
}

impl GatehousePromptDecider {
    pub fn new(server: Gatehouse, timeout: Duration) -> Self {
        Self { server, timeout }
    }

    async fn emit_session_event(
        &self,
        session_id: SessionId,
        event: HarnessEvent,
        add_prompt: Option<RequestId>,
        remove_prompt: Option<RequestId>,
    ) -> Result<(), EgressError> {
        let _guard = self.server.mutation.lock().await;
        let (doc, mut session) = self
            .server
            .document::<SessionRecord>("sessions", &session_id.to_string())
            .await
            .map_err(|err| EgressError::PromptDenied(format!("session unavailable: {err:?}")))?;
        // Preserve worker's contiguous sequence separately so synthesized events never desync ingest.
        if session.last_worker_sequence.is_none() {
            session.last_worker_sequence = Some(session.last_sequence);
        }
        let sequence = session.last_sequence.saturating_add(1);
        session.last_sequence = sequence;
        if let Some(id) = add_prompt {
            session.pending_network_prompts.insert(id);
        }
        if let Some(id) = remove_prompt {
            session.pending_network_prompts.remove(&id);
        }
        let envelope = EventEnvelope {
            session_id,
            sequence,
            emitted_at_unix_ms: crate::service::now_ms(),
            event,
        };
        let event_key = format!("{session_id}-{sequence:020}");
        self.server
            .store
            .apply(vec![
                crate::change(
                    "sessions",
                    &session_id.to_string(),
                    Some(doc.revision),
                    &session,
                )
                .map_err(|_| EgressError::PromptDenied("failed to encode session".into()))?,
                crate::change("session_events", &event_key, None, &envelope)
                    .map_err(|_| EgressError::PromptDenied("failed to encode event".into()))?,
            ])
            .await
            .map_err(|err| EgressError::PromptDenied(err.to_string()))?;
        self.server
            .streams
            .publish_session(session_id, SessionSignal::Event(envelope));
        self.server.changed.notify_waiters();
        Ok(())
    }

    async fn decide_inner(
        &self,
        request: PromptDecisionRequest,
    ) -> Result<NetworkPromptOutcome, EgressError> {
        if self.server.egress_prompts.is_session_granted(
            request.session_id,
            &request.host,
            request.port,
            request.protocol,
        ) {
            return Ok(NetworkPromptOutcome::AllowSession);
        }
        let request_id = RequestId::new();
        let timeout_ms = u64::try_from(self.timeout.as_millis()).unwrap_or(60_000);
        let expires_at_unix_ms = crate::service::now_ms().saturating_add(timeout_ms);
        let rx = self
            .server
            .egress_prompts
            .register_pending(PendingPromptMeta {
                request_id,
                session_id: request.session_id,
                host: request.host.clone(),
                port: request.port,
                protocol: request.protocol,
            });
        let requested = HarnessEvent::NetworkPromptRequested {
            request_id,
            turn_id: None,
            host: request.host.clone(),
            port: request.port,
            protocol: request.protocol,
            resolved_addresses: request.resolved_addresses,
            policy_id: request.policy_id,
            policy_revision: request.policy_revision,
            policy_label: request.policy_label,
            expires_at_unix_ms,
            method: request.method,
            path: request.path,
            git_host_alias: request.git_host_alias,
        };
        if let Err(err) = self
            .emit_session_event(request.session_id, requested, Some(request_id), None)
            .await
        {
            self.server
                .egress_prompts
                .remove_pending(request.session_id, request_id);
            return Err(err);
        }

        match tokio::time::timeout(self.timeout, rx).await {
            Ok(Ok(outcome)) => Ok(outcome),
            Ok(Err(_)) => Ok(NetworkPromptOutcome::Deny),
            Err(_) => {
                self.server
                    .egress_prompts
                    .remove_pending(request.session_id, request_id);
                let resolved = HarnessEvent::NetworkPromptResolved {
                    request_id,
                    turn_id: None,
                    host: request.host,
                    port: request.port,
                    protocol: request.protocol,
                    decision: NetworkPromptOutcome::TimedOut,
                };
                let _ = self
                    .emit_session_event(request.session_id, resolved, None, Some(request_id))
                    .await;
                Ok(NetworkPromptOutcome::TimedOut)
            }
        }
    }
}

impl PromptDecider for GatehousePromptDecider {
    fn decide<'life0, 'async_trait>(
        &'life0 self,
        request: PromptDecisionRequest,
    ) -> Pin<
        Box<dyn Future<Output = Result<NetworkPromptOutcome, EgressError>> + Send + 'async_trait>,
    >
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move { self.decide_inner(request).await })
    }
}
