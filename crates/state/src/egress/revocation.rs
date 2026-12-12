use std::sync::Arc;

use crate::{
    Gatehouse, SessionRecord,
    egress::{EgressControlHub, EgressControlMessage, GatehouseEgressRegistry},
};
use gatehouse_store::Store;
use gatehouse_vault::Vault;
use gatehouse_wire::{EgressPlacement, EgressTrafficEvent};

impl Gatehouse {
    /// Spawns a listener that verifies per-session Vault authorization on Vault edits/revocations.
    /// Holds only weak references so dropping `Gatehouse` releases locks and ends the task cleanly.
    pub fn spawn_vault_revocation_listener(&self) -> Option<tokio::task::JoinHandle<()>> {
        let vault = self.vault.as_ref()?;
        let handle = tokio::runtime::Handle::try_current().ok()?;
        let mut rx = vault.subscribe_revocations();
        let vault_weak = Arc::downgrade(vault);
        let sessions_weak = Arc::downgrade(&self.egress_sessions);
        let control_weak = Arc::downgrade(&self.egress_control);
        let store = self.store.clone();
        Some(handle.spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(notice) => {
                        let (Some(vault), Some(sessions), Some(control)) = (
                            vault_weak.upgrade(),
                            sessions_weak.upgrade(),
                            control_weak.upgrade(),
                        ) else {
                            break;
                        };
                        handle_credential_revocation_inner(
                            &vault,
                            &store,
                            &sessions,
                            &control,
                            &notice.credential_id,
                        )
                        .await;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        tracing::warn!(
                            skipped,
                            "egress revocation listener lagged; re-verifying all active sessions"
                        );
                        let (Some(vault), Some(sessions), Some(control)) = (
                            vault_weak.upgrade(),
                            sessions_weak.upgrade(),
                            control_weak.upgrade(),
                        ) else {
                            break;
                        };
                        reverify_all_active_egress_sessions_inner(
                            &vault, &store, &sessions, &control,
                        )
                        .await;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        }))
    }

    /// Evicts `credential_id` ONLY from sessions that are no longer authorized by Vault.
    pub async fn handle_credential_revocation(&self, credential_id: &str) {
        let Ok(vault) = self.vault() else {
            return;
        };
        handle_credential_revocation_inner(
            vault,
            &self.store,
            &self.egress_sessions,
            &self.egress_control,
            credential_id,
        )
        .await;
    }

    /// Re-verifies every active Tier 1 and Tier 2 session against Vault (used after broadcast lag).
    pub async fn reverify_all_active_egress_sessions(&self) {
        let Ok(vault) = self.vault() else {
            return;
        };
        reverify_all_active_egress_sessions_inner(
            vault,
            &self.store,
            &self.egress_sessions,
            &self.egress_control,
        )
        .await;
    }

    /// Records a telemetry event into rings, persists denials to audit, and fans out via SSE.
    pub async fn record_egress_event(&self, event: EgressTrafficEvent) {
        let stamped = self.egress_traffic.record(event);
        self.egress_traffic
            .persist_audit_if_needed(&self.store, &stamped)
            .await;
        self.streams.publish_egress_event(stamped);
    }
}

async fn handle_credential_revocation_inner(
    vault: &Vault,
    store: &Store,
    egress_sessions: &GatehouseEgressRegistry,
    egress_control: &EgressControlHub,
    credential_id: &str,
) {
    // 1. Check active Tier 2 sessions per-session so grant additions never cause collateral DoS.
    for entry in egress_sessions.entries_using_credential(credential_id) {
        let authorized = vault
            .is_credential_authorized_for_session(entry.session_id, entry.owner_id, credential_id)
            .await
            .unwrap_or(false);
        if !authorized {
            entry.revoke_credential(credential_id);
        }
    }
    // 2. Check active Tier 1 sessions per-session and send/queue revocations for unauthorized ones.
    let mut after = None;
    loop {
        let Ok(page) = store.list_page("sessions", after.as_deref(), 200).await else {
            break;
        };
        for doc in page.documents {
            let Ok(session) = serde_json::from_value::<SessionRecord>(doc.value) else {
                continue;
            };
            if !is_active_status(&session.status)
                || session.egress_placement != EgressPlacement::Orchestrator
            {
                continue;
            }
            let uses = session
                .egress_credential_ids
                .iter()
                .any(|id| id == credential_id)
                || session
                    .credential_requests
                    .iter()
                    .chain(session.profile_credential_requests.iter())
                    .any(|req| req.credential_id == credential_id);
            if !uses {
                continue;
            }
            let authorized = vault
                .is_credential_authorized_for_session(session.id, session.owner_id, credential_id)
                .await
                .unwrap_or(false);
            if !authorized {
                egress_control.send_or_queue_revocation(
                    &session.machine_id,
                    EgressControlMessage::RevokeSessionCredentials {
                        session_id: session.id,
                        credential_ids: vec![credential_id.to_owned()],
                    },
                );
            }
        }
        after = page.next;
        if after.is_none() {
            break;
        }
    }
}

async fn reverify_all_active_egress_sessions_inner(
    vault: &Vault,
    store: &Store,
    egress_sessions: &GatehouseEgressRegistry,
    egress_control: &EgressControlHub,
) {
    for entry in egress_sessions.all_entries() {
        for binding in &entry.context.bindings {
            let authorized = vault
                .is_credential_authorized_for_session(
                    entry.session_id,
                    entry.owner_id,
                    &binding.credential_id,
                )
                .await
                .unwrap_or(false);
            if !authorized {
                entry.revoke_credential(&binding.credential_id);
            }
        }
    }
    let mut after = None;
    loop {
        let Ok(page) = store.list_page("sessions", after.as_deref(), 200).await else {
            break;
        };
        for doc in page.documents {
            let Ok(session) = serde_json::from_value::<SessionRecord>(doc.value) else {
                continue;
            };
            if !is_active_status(&session.status)
                || session.egress_placement != EgressPlacement::Orchestrator
            {
                continue;
            }
            let mut revoked_ids = Vec::new();
            for cred_id in &session.egress_credential_ids {
                let authorized = vault
                    .is_credential_authorized_for_session(session.id, session.owner_id, cred_id)
                    .await
                    .unwrap_or(false);
                if !authorized {
                    revoked_ids.push(cred_id.clone());
                }
            }
            if !revoked_ids.is_empty() {
                egress_control.send_or_queue_revocation(
                    &session.machine_id,
                    EgressControlMessage::RevokeSessionCredentials {
                        session_id: session.id,
                        credential_ids: revoked_ids,
                    },
                );
            }
        }
        after = page.next;
        if after.is_none() {
            break;
        }
    }
}

fn is_active_status(status: &str) -> bool {
    matches!(
        status,
        "preparing" | "pending" | "starting" | "ready" | "running" | "waiting_for_approval"
    )
}
