use crate::{Access, Vault, VaultError, audit::AuditEntry};
use gatehouse_wire::{
    CredentialAuditAction, CredentialAuditTargetKind, CredentialOwner, CredentialPurpose,
};
use zeroize::Zeroizing;

impl Vault {
    /// Resolves a notification destination credential for personal or shared destinations.
    pub async fn resolve_notification(
        &self,
        access: Option<Access>,
        credential_id: &str,
        destination_id: &str,
        is_shared_destination: bool,
    ) -> Result<Zeroizing<String>, VaultError> {
        crate::validation::ensure_id(credential_id)?;
        crate::validation::ensure_id(destination_id)?;
        let (revision, stored) = {
            let _guard = self.lock.lock().await;
            self.authorized_notification(
                access,
                credential_id,
                destination_id,
                is_shared_destination,
            )
            .await?
        };
        let raw = self
            .resolve_stored_value(&stored, revision, || async {
                self.authorized_notification(
                    access,
                    credential_id,
                    destination_id,
                    is_shared_destination,
                )
                .await
                .map(|(rev, _)| rev)
            })
            .await?;
        let trimmed = raw.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty()
            || trimmed.len() > 8192
            || !trimmed.bytes().all(|byte| byte.is_ascii_graphic())
        {
            return Err(VaultError::Invalid("invalid notification secret"));
        }
        let token = Zeroizing::new(trimmed.to_owned());
        if let Some(actor) = access
            .map(|a| a.actor_id)
            .or(match stored.policy().metadata.owner {
                CredentialOwner::User(owner) => Some(owner),
                CredentialOwner::Server => None,
            })
        {
            self.record_audit(AuditEntry {
                actor_user_id: actor,
                action: CredentialAuditAction::LeaseRedeemed,
                target_kind: CredentialAuditTargetKind::Credential,
                target_id: credential_id.to_owned(),
                grant_id: None,
                session_id: None,
                detail: format!("purpose=notification destination={destination_id}"),
            })
            .await?;
        }
        Ok(token)
    }

    async fn authorized_notification(
        &self,
        access: Option<Access>,
        credential_id: &str,
        destination_id: &str,
        is_shared_destination: bool,
    ) -> Result<(u64, crate::model::StoredCredential), VaultError> {
        let (revision, stored) = self.load(credential_id).await?;
        let meta = &stored.policy().metadata;
        if !meta.is_active
            || meta.git.is_some()
            || meta.ai.is_some()
            || !meta.allowed_deliveries.iter().any(|delivery| {
                delivery.purpose == CredentialPurpose::Notification
                    && delivery.recipient == destination_id
            })
        {
            return Err(VaultError::Denied);
        }
        if is_shared_destination {
            if meta.owner != CredentialOwner::Server {
                return Err(VaultError::Denied);
            }
        } else {
            let access = access.ok_or(VaultError::Denied)?;
            self.user(access.actor_id).await?;
            self.ensure_use(access, stored.policy()).await?;
        }
        Ok((revision, stored))
    }
}
