use crate::{Access, Vault, VaultError};
use gatehouse_store::Change;
use gatehouse_wire::{
    ActorId, CredentialAuditAction, CredentialAuditPage, CredentialAuditRecord,
    CredentialAuditTargetKind, CredentialSubject, EnsureValid, MAX_AUDIT_DETAIL_BYTES,
    MAX_AUDIT_GRANT_ID_BYTES, MAX_AUDIT_TARGET_ID_BYTES, SessionId,
};
use std::sync::atomic::Ordering;

pub(crate) const AUDIT_KIND: &str = "credential_audit";
pub const DEFAULT_AUDIT_LIMIT: u64 = 50;
pub const MAX_AUDIT_LIMIT: u64 = 200;
const MAX_AUDIT_RECORDS: usize = 10_000;
const AUDIT_TRIM_INTERVAL: u64 = 64;

#[derive(Debug, Default, Clone)]
pub struct CredentialAuditQuery {
    pub before: Option<String>,
    pub limit: Option<u64>,
    pub target_kind: Option<CredentialAuditTargetKind>,
    pub target_id: Option<String>,
    pub actor_user_id: Option<ActorId>,
}

pub(crate) struct AuditEntry {
    pub actor_user_id: ActorId,
    pub action: CredentialAuditAction,
    pub target_kind: CredentialAuditTargetKind,
    pub target_id: String,
    pub grant_id: Option<String>,
    pub session_id: Option<SessionId>,
    pub detail: String,
}

impl Vault {
    /// Returns newest-first metadata-only credential audit records for administrators.
    pub async fn list_audit(
        &self,
        access: Access,
        query: CredentialAuditQuery,
    ) -> Result<CredentialAuditPage, VaultError> {
        self.ensure_admin(access).await?;
        let limit = query.limit.unwrap_or(DEFAULT_AUDIT_LIMIT);
        if !(1..=MAX_AUDIT_LIMIT).contains(&limit) {
            return Err(VaultError::Invalid("audit limit must be 1 to 200"));
        }
        if let Some(before) = &query.before {
            crate::validation::ensure_id(before)?;
        }
        if let Some(target_id) = &query.target_id
            && (target_id.is_empty()
                || target_id.len() > MAX_AUDIT_TARGET_ID_BYTES
                || target_id.chars().any(char::is_control))
        {
            return Err(VaultError::Invalid("invalid audit target filter"));
        }
        if let Some(actor) = query.actor_user_id {
            actor
                .ensure_valid()
                .map_err(|_| VaultError::Invalid("invalid audit actor filter"))?;
        }
        let target_count = usize::try_from(limit).unwrap_or(50);
        let mut cursor = query.before.clone();
        let mut items = Vec::with_capacity(target_count);
        let mut has_more = false;
        loop {
            let page = self
                .store
                .list_prefix_before(AUDIT_KIND, "", cursor.as_deref(), MAX_AUDIT_LIMIT)
                .await?;
            for document in page.documents {
                let record: CredentialAuditRecord = serde_json::from_value(document.value)?;
                if !matches_query(&record, &query) {
                    continue;
                }
                if items.len() == target_count {
                    has_more = true;
                    break;
                }
                items.push(record);
            }
            if has_more || page.next.is_none() {
                break;
            }
            cursor = page.next;
        }
        let next = if has_more {
            items.last().map(|record| record.id.clone())
        } else {
            None
        };
        Ok(CredentialAuditPage { items, next })
    }

    /// Appends a metadata-only revocation record when a session is stopped or marked.
    pub async fn record_session_revocation(
        &self,
        access: Access,
        session_id: SessionId,
        reason: &str,
    ) -> Result<(), VaultError> {
        session_id
            .ensure_valid()
            .map_err(|_| VaultError::Invalid("invalid session ID"))?;
        self.user(access.actor_id).await?;
        self.record_audit(AuditEntry {
            actor_user_id: access.actor_id,
            action: CredentialAuditAction::SessionRevoked,
            target_kind: CredentialAuditTargetKind::Session,
            target_id: session_id.to_string(),
            grant_id: None,
            session_id: Some(session_id),
            detail: reason.to_owned(),
        })
        .await
    }

    /// Appends a metadata-only audit entry for external MCP catalog or injection events.
    pub async fn record_mcp_audit(
        &self,
        actor_user_id: ActorId,
        action: CredentialAuditAction,
        server_id: &str,
        session_id: Option<SessionId>,
        detail: &str,
    ) -> Result<(), VaultError> {
        actor_user_id
            .ensure_valid()
            .map_err(|_| VaultError::Invalid("invalid actor ID"))?;
        if let Some(id) = session_id {
            id.ensure_valid()
                .map_err(|_| VaultError::Invalid("invalid session ID"))?;
        }
        self.record_audit(AuditEntry {
            actor_user_id,
            action,
            target_kind: CredentialAuditTargetKind::McpServer,
            target_id: server_id.to_owned(),
            grant_id: None,
            session_id,
            detail: detail.to_owned(),
        })
        .await
    }

    pub(crate) async fn record_audit(&self, entry: AuditEntry) -> Result<(), VaultError> {
        let recorded_at = crate::state::now()?;
        let millis = crate::state::now_millis()?;
        let sequence = self.audit_sequence.fetch_add(1, Ordering::Relaxed);
        let mut nonce = [0u8; 2];
        getrandom::fill(&mut nonce).map_err(|_| VaultError::Encryption)?;
        let id = format!(
            "{millis:020}-{:08}-{}",
            sequence % 100_000_000,
            hex::encode(nonce)
        );
        let record = CredentialAuditRecord {
            id: id.clone(),
            recorded_at,
            actor_user_id: entry.actor_user_id,
            action: entry.action,
            target_kind: entry.target_kind,
            target_id: sanitize_text(&entry.target_id, MAX_AUDIT_TARGET_ID_BYTES),
            grant_id: entry
                .grant_id
                .map(|value| sanitize_text(&value, MAX_AUDIT_GRANT_ID_BYTES)),
            session_id: entry.session_id,
            detail: sanitize_text(&entry.detail, MAX_AUDIT_DETAIL_BYTES),
        };
        record
            .ensure_valid()
            .map_err(|_| VaultError::Invalid("invalid audit record"))?;
        self.store
            .apply(vec![Change {
                kind: AUDIT_KIND.into(),
                id,
                expected_revision: None,
                value: Some(serde_json::to_value(&record)?),
            }])
            .await?;
        if sequence > 0 && sequence.is_multiple_of(AUDIT_TRIM_INTERVAL) {
            let _ = self.trim_audit_to(MAX_AUDIT_RECORDS).await;
        }
        Ok(())
    }

    /// Prunes the oldest audit entries beyond `max_records` so storage stays bounded.
    pub(crate) async fn trim_audit_to(&self, max_records: usize) -> Result<usize, VaultError> {
        let mut ids = Vec::new();
        let mut after = None;
        loop {
            let page = self
                .store
                .list_page(AUDIT_KIND, after.as_deref(), 1000)
                .await?;
            for document in page.documents {
                ids.push((document.id, document.revision));
            }
            after = page.next;
            if after.is_none() {
                break;
            }
        }
        if ids.len() <= max_records {
            return Ok(0);
        }
        let excess = ids.len() - max_records;
        let mut removed = 0;
        for chunk in ids[..excess].chunks(100) {
            let changes = chunk
                .iter()
                .map(|(id, revision)| Change {
                    kind: AUDIT_KIND.into(),
                    id: id.clone(),
                    expected_revision: Some(*revision),
                    value: None,
                })
                .collect();
            self.store.apply(changes).await?;
            removed += chunk.len();
        }
        let _ = self.store.purge_deleted(AUDIT_KIND, 1000).await;
        Ok(removed)
    }
}

pub(crate) fn grant_descriptor(credential_id: &str, subject: &CredentialSubject) -> String {
    match subject {
        CredentialSubject::User(actor) => format!("{credential_id}:user:{actor}"),
        CredentialSubject::Team(team) => format!("{credential_id}:team:{team}"),
    }
}

fn matches_query(record: &CredentialAuditRecord, query: &CredentialAuditQuery) -> bool {
    query
        .target_kind
        .is_none_or(|kind| record.target_kind == kind)
        && query
            .target_id
            .as_deref()
            .is_none_or(|id| record.target_id == id)
        && query
            .actor_user_id
            .is_none_or(|actor| record.actor_user_id == actor)
}

fn sanitize_text(value: &str, max_bytes: usize) -> String {
    let mut output = String::with_capacity(value.len().min(max_bytes));
    for ch in value.chars() {
        let ch = if ch.is_control() { ' ' } else { ch };
        if output.len() + ch.len_utf8() > max_bytes {
            break;
        }
        output.push(ch);
    }
    output
}
