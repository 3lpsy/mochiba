use super::enforce::{SessionActionTaken, enforce_session_revocation, is_terminal};
use gatehouse_vault::Access;
use gatehouse_wire::{ActorId, SessionId};
use mochiba_state::{Gatehouse, Principal, ServerError, SessionRecord};
use std::{collections::BTreeSet, future::Future};

#[derive(Debug, Clone, Copy)]
pub enum RevocationTrigger<'a> {
    CredentialDeactivated { credential_id: &'a str },
    GrantRevoked { credential_id: &'a str },
    TeamChanged { team_id: &'a str },
    UserDisabled { actor_id: ActorId },
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RevocationOutcome {
    pub revoked_leases: usize,
    pub stopped_sessions: usize,
    pub cancelled_sessions: usize,
    pub pending_disconnect_sessions: usize,
}

pub trait SessionRevocation {
    fn supervise_revocation(
        &self,
        actor: &Principal,
        trigger: RevocationTrigger<'_>,
    ) -> impl Future<Output = Result<RevocationOutcome, ServerError>> + Send;
}

impl SessionRevocation for Gatehouse {
    async fn supervise_revocation(
        &self,
        actor: &Principal,
        trigger: RevocationTrigger<'_>,
    ) -> Result<RevocationOutcome, ServerError> {
        let Ok(vault) = self.vault() else {
            return Ok(RevocationOutcome::default());
        };
        let access = Access {
            actor_id: actor.actor_id,
            is_admin: actor.is_admin,
        };
        let reason = trigger_reason(trigger);
        let mut outcome = RevocationOutcome::default();
        let candidates = affected_sessions(self, vault, trigger).await?;
        for session_id in candidates {
            outcome.revoked_leases += vault
                .revoke_leases_for_session(access, session_id, &reason)
                .await?;
            match enforce_session_revocation(self, session_id, &reason).await? {
                SessionActionTaken::Stopped => outcome.stopped_sessions += 1,
                SessionActionTaken::Cancelled => outcome.cancelled_sessions += 1,
                SessionActionTaken::MarkedPending => outcome.pending_disconnect_sessions += 1,
                SessionActionTaken::None => continue,
            }
            vault
                .record_session_revocation(access, session_id, &reason)
                .await?;
        }
        outcome.revoked_leases += match trigger {
            RevocationTrigger::UserDisabled { actor_id } => {
                vault
                    .revoke_leases_for_actor(access, actor_id, &reason)
                    .await?
            }
            RevocationTrigger::CredentialDeactivated { credential_id }
            | RevocationTrigger::GrantRevoked { credential_id } => {
                vault
                    .revoke_unauthorized_leases(access, Some(credential_id), &reason)
                    .await?
            }
            RevocationTrigger::TeamChanged { .. } => {
                vault
                    .revoke_unauthorized_leases(access, None, &reason)
                    .await?
            }
        };
        Ok(outcome)
    }
}

fn trigger_reason(trigger: RevocationTrigger<'_>) -> String {
    match trigger {
        RevocationTrigger::CredentialDeactivated { credential_id } => {
            format!("credential_deactivated:{credential_id}")
        }
        RevocationTrigger::GrantRevoked { credential_id } => {
            format!("grant_revoked:{credential_id}")
        }
        RevocationTrigger::TeamChanged { team_id } => format!("team_revoked:{team_id}"),
        RevocationTrigger::UserDisabled { actor_id } => format!("user_disabled:{actor_id}"),
    }
}

async fn affected_sessions(
    server: &Gatehouse,
    vault: &gatehouse_vault::Vault,
    trigger: RevocationTrigger<'_>,
) -> Result<Vec<SessionId>, ServerError> {
    let mut matched = Vec::new();
    let mut after = None;
    loop {
        let page = server
            .store
            .list_page("sessions", after.as_deref(), 200)
            .await?;
        for document in page.documents {
            let Ok(session) = serde_json::from_value::<SessionRecord>(document.value) else {
                continue;
            };
            if is_terminal(&session.status) {
                continue;
            }
            if is_session_revoked(vault, &session, trigger).await? {
                matched.push(session.id);
            }
        }
        after = page.next;
        if after.is_none() {
            break;
        }
    }
    Ok(matched)
}

async fn is_session_revoked(
    vault: &gatehouse_vault::Vault,
    session: &SessionRecord,
    trigger: RevocationTrigger<'_>,
) -> Result<bool, ServerError> {
    match trigger {
        RevocationTrigger::UserDisabled { actor_id } => Ok(session.owner_id == actor_id),
        RevocationTrigger::CredentialDeactivated { credential_id }
        | RevocationTrigger::GrantRevoked { credential_id } => {
            let referenced = session_credential_ids(vault, session).await?;
            if !referenced.contains(credential_id) {
                return Ok(false);
            }
            Ok(!vault
                .is_credential_authorized_for_session(session.id, session.owner_id, credential_id)
                .await?)
        }
        RevocationTrigger::TeamChanged { .. } => {
            let referenced = session_credential_ids(vault, session).await?;
            for credential_id in referenced {
                if !vault
                    .is_credential_authorized_for_session(
                        session.id,
                        session.owner_id,
                        &credential_id,
                    )
                    .await?
                {
                    return Ok(true);
                }
            }
            Ok(false)
        }
    }
}

async fn session_credential_ids(
    vault: &gatehouse_vault::Vault,
    session: &SessionRecord,
) -> Result<BTreeSet<String>, ServerError> {
    let mut ids: BTreeSet<String> = session
        .credential_requests
        .iter()
        .chain(session.profile_credential_requests.iter())
        .chain(session.remote_asset_credential_requests.iter())
        .map(|request| request.credential_id.clone())
        .collect();
    ids.extend(session.egress_credential_ids.iter().cloned());
    for leased in vault.session_leased_credentials(session.id).await? {
        ids.insert(leased);
    }
    Ok(ids)
}
