use crate::{
    Access, LeaseRequest, Vault, VaultError, audit::AuditEntry,
    lease_cleanup::EXPIRED_LEASE_GRACE_SECONDS, lease_revocation::matched_grant_descriptor,
    model::SecretPolicy,
};
use gatehouse_store::Change;
use gatehouse_wire::{
    CredentialAuditAction, CredentialAuditTargetKind, CredentialLease, EnsureValid,
    StartSessionEnvelope,
};
use orch_runtime::SecretString;
use orch_secrets::{CredentialPolicy, CredentialUseGrant};
use sha2::{Digest, Sha256};

const ISSUANCE_SWEEP_LIMIT: usize = 64;

impl Vault {
    pub async fn lease(
        &self,
        access: Access,
        request: LeaseRequest,
    ) -> Result<CredentialLease, VaultError> {
        let _guard = self.lock.lock().await;
        self.user(access.actor_id).await?;
        request
            .session_id
            .ensure_valid()
            .map_err(|_| VaultError::Invalid("invalid session ID"))?;
        if !(1..=300).contains(&request.ttl_seconds) {
            return Err(VaultError::Invalid("lease TTL must be 1 to 300 seconds"));
        }
        let (_, stored) = self.load(&request.credential_id).await?;
        let session = self
            .store
            .get("sessions", &request.session_id.to_string())
            .await?
            .ok_or(VaultError::Denied)?;
        let start: StartSessionEnvelope = serde_json::from_value(
            session
                .value
                .get("start")
                .cloned()
                .ok_or(VaultError::Denied)?,
        )?;
        let machine = session
            .value
            .get("machine_id")
            .and_then(serde_json::Value::as_str)
            .ok_or(VaultError::Denied)?;
        let now = crate::state::now()?;
        let lease = CredentialLease {
            credential_id: request.credential_id,
            version: stored.policy().version,
            actor_id: access.actor_id,
            session_id: request.session_id,
            orchestrator_id: machine.into(),
            profile_id: start.request.profile_id,
            harness: start.request.harness,
            environment_name: request.environment_name,
            purpose: request.purpose,
            recipient: request.recipient,
            expires_at_unix_seconds: now
                .checked_add(request.ttl_seconds)
                .ok_or(VaultError::Expired)?,
        };
        lease
            .ensure_valid()
            .map_err(|_| VaultError::Invalid("invalid lease scope"))?;
        let grant_id = self
            .ensure_lease(&lease, stored.policy(), now, true)
            .await?;
        let id = lease_id(&lease)?;
        if self.store.get("credential_leases", &id).await?.is_none() {
            self.store
                .apply(vec![Change {
                    kind: "credential_leases".into(),
                    id: id.clone(),
                    expected_revision: None,
                    value: Some(serde_json::to_value(&lease)?),
                }])
                .await?;
            self.record_audit(AuditEntry {
                actor_user_id: lease.actor_id,
                action: CredentialAuditAction::LeaseIssued,
                target_kind: CredentialAuditTargetKind::Lease,
                target_id: id,
                grant_id,
                session_id: Some(lease.session_id),
                detail: format!(
                    "credential={} version={} orchestrator={}",
                    lease.credential_id, lease.version, lease.orchestrator_id
                ),
            })
            .await?;
        }
        let _ = self
            .sweep_expired_leases_locked(now, EXPIRED_LEASE_GRACE_SECONDS, ISSUANCE_SWEEP_LIMIT)
            .await;
        Ok(lease)
    }

    /// The caller supplies the machine identity authenticated by the control transport.
    pub async fn redeem(
        &self,
        authenticated_orchestrator_id: &str,
        lease: &CredentialLease,
    ) -> Result<SecretString, VaultError> {
        self.redeem_for_machine(authenticated_orchestrator_id, false, lease)
            .await
    }

    /// Redeems a lease for an authenticated machine, hard-denying Tier 2 / JIT egress leases.
    pub async fn redeem_for_machine(
        &self,
        authenticated_orchestrator_id: &str,
        is_jit_worker: bool,
        lease: &CredentialLease,
    ) -> Result<SecretString, VaultError> {
        lease.ensure_valid().map_err(|_| VaultError::Denied)?;
        if authenticated_orchestrator_id != lease.orchestrator_id {
            return Err(VaultError::Denied);
        }
        let is_egress_purpose = matches!(
            lease.purpose,
            gatehouse_wire::CredentialPurpose::EgressInjection
                | gatehouse_wire::CredentialPurpose::GitSshProxy
        );
        if is_egress_purpose && is_jit_worker {
            return Err(VaultError::Denied);
        }
        let (stored, grant_id) = {
            let _guard = self.lock.lock().await;
            if is_egress_purpose
                && self
                    .is_egress_redemption_blocked(lease, crate::state::now()?)
                    .await?
            {
                return Err(VaultError::Denied);
            }
            self.authorized_lease(lease).await?
        };
        let value = match &stored.policy().source {
            None => self.decrypt(&stored)?,
            Some(alias) => {
                let value = self.resolve_external(&stored, alias).await?;
                let _guard = self.lock.lock().await;
                if is_egress_purpose
                    && self
                        .is_egress_redemption_blocked(lease, crate::state::now()?)
                        .await?
                {
                    return Err(VaultError::Denied);
                }
                self.authorized_lease(lease).await?;
                value
            }
        };
        self.record_audit(AuditEntry {
            actor_user_id: lease.actor_id,
            action: CredentialAuditAction::LeaseRedeemed,
            target_kind: CredentialAuditTargetKind::Lease,
            target_id: lease_id(lease)?,
            grant_id,
            session_id: Some(lease.session_id),
            detail: format!(
                "credential={} version={} orchestrator={authenticated_orchestrator_id}",
                lease.credential_id, lease.version
            ),
        })
        .await?;
        Ok(value)
    }

    async fn authorized_lease(
        &self,
        lease: &CredentialLease,
    ) -> Result<(crate::model::StoredCredential, Option<String>), VaultError> {
        let now = crate::state::now()?;
        if now >= lease.expires_at_unix_seconds {
            return Err(VaultError::Expired);
        }
        let issued = self
            .store
            .get("credential_leases", &lease_id(lease)?)
            .await?
            .ok_or(VaultError::Denied)?;
        let issued: CredentialLease = serde_json::from_value(issued.value)?;
        if &issued != lease {
            return Err(VaultError::Denied);
        }
        let (_, stored) = self.load(&lease.credential_id).await?;
        let grant_id = self
            .ensure_lease(lease, stored.policy(), now, false)
            .await?;
        Ok((stored, grant_id))
    }

    pub async fn revoke_lease(
        &self,
        access: Access,
        lease: &CredentialLease,
    ) -> Result<(), VaultError> {
        let _guard = self.lock.lock().await;
        let user = self.user(access.actor_id).await?;
        if access.actor_id != lease.actor_id && !(access.is_admin && user.principal.is_admin) {
            return Err(VaultError::Denied);
        }
        let id = lease_id(lease)?;
        if let Some(record) = self.store.get("credential_leases", &id).await? {
            self.store
                .apply(vec![Change {
                    kind: "credential_leases".into(),
                    id: id.clone(),
                    expected_revision: Some(record.revision),
                    value: None,
                }])
                .await?;
            self.record_audit(AuditEntry {
                actor_user_id: access.actor_id,
                action: CredentialAuditAction::LeaseRevoked,
                target_kind: CredentialAuditTargetKind::Lease,
                target_id: id,
                grant_id: None,
                session_id: Some(lease.session_id),
                detail: format!(
                    "credential={} version={} reason=manual",
                    lease.credential_id, lease.version
                ),
            })
            .await?;
        }
        Ok(())
    }

    async fn ensure_lease(
        &self,
        lease: &CredentialLease,
        policy: &SecretPolicy,
        now: u64,
        is_preparing_allowed: bool,
    ) -> Result<Option<String>, VaultError> {
        if matches!(
            lease.purpose,
            gatehouse_wire::CredentialPurpose::GitHosting
                | gatehouse_wire::CredentialPurpose::Notification
        ) {
            return Err(VaultError::Denied);
        }
        let (scope, facts) = self.facts(lease, now, is_preparing_allowed).await?;
        let metadata = &policy.metadata;
        self.ensure_ai_lease(metadata, lease).await?;
        let grant_id =
            matched_grant_descriptor(policy, lease.actor_id, &facts.active_team_ids, now);
        let mut allowed_environment_names = metadata.allowed_environment_names.clone();
        if allowed_environment_names.is_empty()
            && matches!(
                lease.purpose,
                gatehouse_wire::CredentialPurpose::EgressInjection
                    | gatehouse_wire::CredentialPurpose::GitSshProxy
            )
            && matches!(
                lease.environment_name.as_str(),
                "EGRESS_INJECTION" | "GIT_SSH_PROXY"
            )
        {
            allowed_environment_names.push(lease.environment_name.clone());
        }
        let mut allowed_deliveries: Vec<_> = metadata
            .allowed_deliveries
            .iter()
            .map(|delivery| (delivery.purpose, delivery.recipient.clone()))
            .collect();
        if lease.purpose == gatehouse_wire::CredentialPurpose::EgressInjection
            && lease.recipient.starts_with("egress:")
        {
            let has_wildcard = metadata.allowed_deliveries.iter().any(|d| {
                d.purpose == gatehouse_wire::CredentialPurpose::EgressInjection
                    && d.recipient == "egress:*"
            });
            let is_ai_provider = metadata.ai.is_some()
                && metadata.allowed_deliveries.iter().any(|d| {
                    d.purpose == gatehouse_wire::CredentialPurpose::HarnessEnvironment
                        && d.recipient == "provider"
                });
            if has_wildcard || is_ai_provider {
                allowed_deliveries.push((lease.purpose, lease.recipient.clone()));
            }
        }
        let policy = CredentialPolicy {
            credential_id: metadata.id.clone(),
            version: policy.version,
            owner: metadata.owner.clone(),
            is_active: metadata.is_active,
            allowed_profiles: metadata.allowed_profiles.clone(),
            allowed_harnesses: metadata.allowed_harnesses.clone(),
            allowed_environment_names,
            allowed_deliveries,
            grants: policy
                .grants
                .iter()
                .map(|grant| CredentialUseGrant {
                    subject: grant.subject.clone(),
                    is_active: grant.is_active,
                    expires_at_unix_seconds: grant.expires_at_unix_seconds,
                })
                .collect(),
        };
        orch_secrets::authorize(lease, &scope, &policy, &facts, now)
            .map_err(|_| VaultError::Denied)?;
        Ok(grant_id)
    }
}

fn lease_id(lease: &CredentialLease) -> Result<String, VaultError> {
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(lease)?)))
}
