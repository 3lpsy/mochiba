use crate::{Access, Vault, VaultError, audit::AuditEntry};
use gatehouse_wire::{
    ActorId, CredentialAuditAction, CredentialAuditTargetKind, EnsureValid, HarnessKind, ProfileId,
    SessionId,
};

const MAX_AUDITED_DELIVERIES_CACHE: usize = 4_096;

impl Vault {
    /// Verify live asset credential authorization without decrypting or issuing secret leases.
    pub async fn ensure_asset_delivery_authorized(
        &self,
        actor_id: ActorId,
        profile_id: ProfileId,
        harness: HarnessKind,
        credential_id: &str,
        source_id: &str,
    ) -> Result<(), VaultError> {
        crate::validation::ensure_id(credential_id)?;
        crate::validation::ensure_id(source_id)?;
        let _guard = self.lock.lock().await;
        let access = Access {
            actor_id,
            is_admin: false,
        };
        self.authorized_asset_session(access, credential_id, source_id, profile_id, harness)
            .await?;
        Ok(())
    }

    /// Authorize server-side `RemoteAssetBlob` delivery and record a deduplicated metadata audit.
    #[allow(clippy::too_many_arguments)]
    pub async fn authorize_asset_delivery(
        &self,
        actor_id: ActorId,
        session_id: SessionId,
        orchestrator_id: &str,
        profile_id: ProfileId,
        harness: HarnessKind,
        credential_id: &str,
        source_id: &str,
    ) -> Result<(), VaultError> {
        session_id
            .ensure_valid()
            .map_err(|_| VaultError::Invalid("invalid session ID"))?;
        crate::validation::ensure_id(credential_id)?;
        crate::validation::ensure_id(source_id)?;
        let (version, grant_id) = {
            let _guard = self.lock.lock().await;
            let access = Access {
                actor_id,
                is_admin: false,
            };
            let (_, stored, grant_id) = self
                .authorized_asset_session(access, credential_id, source_id, profile_id, harness)
                .await?;
            (stored.policy().version, grant_id)
        };
        let should_audit = {
            let mut seen = self
                .audited_asset_deliveries
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if seen.len() >= MAX_AUDITED_DELIVERIES_CACHE {
                seen.clear();
            }
            seen.insert((session_id, credential_id.to_owned(), version))
        };
        if should_audit {
            self.record_audit(AuditEntry {
                actor_user_id: actor_id,
                action: CredentialAuditAction::LeaseRedeemed,
                target_kind: CredentialAuditTargetKind::Credential,
                target_id: credential_id.to_owned(),
                grant_id,
                session_id: Some(session_id),
                detail: format!(
                    "credential={credential_id} purpose=asset_delivery source={source_id} orchestrator={orchestrator_id} version={version}"
                ),
            })
            .await?;
        }
        Ok(())
    }
}
