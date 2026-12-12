use std::future::Future;

use gatehouse_wire::{
    AgentToolPolicy, CreateCrossSessionGrant, CrossSessionAccessGrant, CrossSessionGrantPage,
    CrossSessionPermission, EnsureValid, SessionId,
};
use mochiba_state::{Gatehouse, Principal, ServerError, SessionRecord, service::now};

use crate::grants_auth::check_cross_session_authorized;
use crate::policy::{AgentToolPolicyService as _, ensure_owner_or_admin};

pub(crate) const GRANTS_KIND: &str = "agent_tool_grants";

pub trait CrossSessionGrants {
    fn create_cross_session_grant(
        &self,
        actor: &Principal,
        source: SessionId,
        request: CreateCrossSessionGrant,
    ) -> impl Future<Output = Result<CrossSessionAccessGrant, ServerError>> + Send;

    fn revoke_cross_session_grant(
        &self,
        actor: &Principal,
        source: SessionId,
        target: SessionId,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;

    fn list_session_grants(
        &self,
        actor: &Principal,
        source: SessionId,
    ) -> impl Future<Output = Result<Vec<CrossSessionAccessGrant>, ServerError>> + Send;

    fn list_active_grants(
        &self,
        actor: &Principal,
        after: Option<&str>,
    ) -> impl Future<Output = Result<CrossSessionGrantPage, ServerError>> + Send;

    fn is_cross_session_authorized(
        &self,
        owner: &Principal,
        caller: &SessionRecord,
        target: &SessionRecord,
        effective_policy: &AgentToolPolicy,
        permission: CrossSessionPermission,
    ) -> impl Future<Output = Result<bool, ServerError>> + Send;
}

impl CrossSessionGrants for Gatehouse {
    async fn create_cross_session_grant(
        &self,
        actor: &Principal,
        source: SessionId,
        request: CreateCrossSessionGrant,
    ) -> Result<CrossSessionAccessGrant, ServerError> {
        source.ensure_valid().map_err(|_| ServerError::Invalid)?;
        request.ensure_valid().map_err(|_| ServerError::Invalid)?;
        if source == request.target_session_id {
            return Err(ServerError::Invalid);
        }
        let _guard = self.mutation.lock().await;
        let (_, source_session): (_, SessionRecord) =
            self.document("sessions", &source.to_string()).await?;
        let (_, target_session): (_, SessionRecord) = self
            .document("sessions", &request.target_session_id.to_string())
            .await?;
        // Single-owner invariant holds even when an admin manages grants on a user's behalf.
        if source_session.owner_id != target_session.owner_id {
            return Err(ServerError::Forbidden);
        }
        if !actor.is_admin && source_session.owner_id != actor.actor_id {
            return Err(ServerError::Forbidden);
        }
        let (_, _, effective) = self.effective_agent_tool_policy(source).await?;
        if !effective.enabled || !effective.allow_explicit_grants {
            return Err(ServerError::Forbidden);
        }
        let created_at = now();
        let expires_at = request
            .expires_in_seconds
            .map(|ttl| created_at.saturating_add(ttl));
        let grant = CrossSessionAccessGrant {
            source_session_id: source,
            target_session_id: request.target_session_id,
            owner_id: source_session.owner_id,
            permissions: request.permissions,
            created_by: actor.actor_id,
            created_at_unix_seconds: created_at,
            expires_at_unix_seconds: expires_at,
            revoked_at_unix_seconds: None,
        };
        grant.ensure_valid().map_err(|_| ServerError::Invalid)?;
        let key = grant_key(source, request.target_session_id);
        let existing = self.store.get(GRANTS_KIND, &key).await?;
        self.save(GRANTS_KIND, &key, existing.map(|doc| doc.revision), &grant)
            .await?;
        Ok(grant)
    }

    async fn revoke_cross_session_grant(
        &self,
        actor: &Principal,
        source: SessionId,
        target: SessionId,
    ) -> Result<(), ServerError> {
        let _guard = self.mutation.lock().await;
        let (_, source_session): (_, SessionRecord) =
            self.document("sessions", &source.to_string()).await?;
        ensure_owner_or_admin(actor, &source_session)?;
        let key = grant_key(source, target);
        let (doc, mut grant): (_, CrossSessionAccessGrant) =
            self.document(GRANTS_KIND, &key).await?;
        if grant.revoked_at_unix_seconds.is_none() {
            grant.revoked_at_unix_seconds = Some(now());
            self.save(GRANTS_KIND, &key, Some(doc.revision), &grant)
                .await?;
        }
        Ok(())
    }

    async fn list_session_grants(
        &self,
        actor: &Principal,
        source: SessionId,
    ) -> Result<Vec<CrossSessionAccessGrant>, ServerError> {
        let (_, source_session): (_, SessionRecord) =
            self.document("sessions", &source.to_string()).await?;
        ensure_owner_or_admin(actor, &source_session)?;
        let prefix = format!("{source}:");
        let current = now();
        let mut grants = Vec::new();
        let mut after: Option<String> = None;
        loop {
            let page = self
                .store
                .list_prefix(GRANTS_KIND, &prefix, after.as_deref(), 100)
                .await?;
            for doc in page.documents {
                let grant: CrossSessionAccessGrant =
                    serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
                if grant.is_active(current) {
                    grants.push(grant);
                }
            }
            after = page.next;
            if after.is_none() {
                break;
            }
        }
        Ok(grants)
    }

    async fn list_active_grants(
        &self,
        actor: &Principal,
        after: Option<&str>,
    ) -> Result<CrossSessionGrantPage, ServerError> {
        const PAGE_LIMIT: usize = 100;
        let current = now();
        let mut items = Vec::new();
        let mut scan_after = after.map(str::to_owned);
        let mut has_more = false;
        loop {
            let page = self
                .store
                .list_page(GRANTS_KIND, scan_after.as_deref(), 100)
                .await?;
            for doc in page.documents {
                let grant: CrossSessionAccessGrant =
                    serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
                if grant.is_active(current) && (actor.is_admin || grant.owner_id == actor.actor_id)
                {
                    if items.len() == PAGE_LIMIT {
                        has_more = true;
                        break;
                    }
                    items.push(grant);
                }
            }
            if has_more || page.next.is_none() {
                break;
            }
            scan_after = page.next;
        }
        // Cursor uses the last authorized item returned so foreign session IDs never leak.
        let next = if has_more {
            items
                .last()
                .map(|last| grant_key(last.source_session_id, last.target_session_id))
        } else {
            None
        };
        Ok(CrossSessionGrantPage { items, next })
    }

    async fn is_cross_session_authorized(
        &self,
        owner: &Principal,
        caller: &SessionRecord,
        target: &SessionRecord,
        effective_policy: &AgentToolPolicy,
        permission: CrossSessionPermission,
    ) -> Result<bool, ServerError> {
        check_cross_session_authorized(self, owner, caller, target, effective_policy, permission)
            .await
    }
}

pub(crate) fn grant_key(source: SessionId, target: SessionId) -> String {
    format!("{source}:{target}")
}
