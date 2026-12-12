use std::collections::BTreeSet;

use gatehouse_wire::{CredentialLease, CredentialPurpose, EnsureValid};
use orch_runtime::{LaunchSpec, SecretString};

use crate::{
    AccessFacts, CredentialPolicy, SecretError, SessionCredentialScope, StagedAuthSnapshot,
    authorize,
    provider_env::{apply_bedrock_lease, ensure_coherent_provider_env, is_bedrock_lease},
};

/// Validate scope against the authenticated assignment and current session ownership.
/// Load current grants and membership on every redemption, including resumes.
pub trait CredentialAuthority: Send + Sync {
    fn current_access(
        &self,
        lease: &CredentialLease,
        scope: &SessionCredentialScope,
    ) -> Result<(CredentialPolicy, AccessFacts), SecretError>;
}

/// Vault, platform keyring, and Gatehouse adapters return values only to the broker.
pub trait CredentialSource: Send + Sync {
    fn load(&self, credential_id: &str, version: u64) -> Result<SecretString, SecretError>;
}

pub trait CredentialBroker: Send + Sync {
    fn redeem(
        &self,
        lease: &CredentialLease,
        scope: &SessionCredentialScope,
        now: u64,
    ) -> Result<SecretString, SecretError>;
}

pub struct AuthorizedCredentialBroker<A, S> {
    pub authority: A,
    pub source: S,
}

impl<A: CredentialAuthority, S: CredentialSource> CredentialBroker
    for AuthorizedCredentialBroker<A, S>
{
    fn redeem(
        &self,
        lease: &CredentialLease,
        scope: &SessionCredentialScope,
        now: u64,
    ) -> Result<SecretString, SecretError> {
        lease.ensure_valid().map_err(|_| SecretError::Invalid)?;
        let (policy, facts) = self.authority.current_access(lease, scope)?;
        authorize(lease, scope, &policy, &facts, now)?;
        self.source.load(&lease.credential_id, lease.version)
    }
}

/// Keep only references between launches so current authority controls every injection.
#[derive(Debug, Clone, serde::Serialize)]
pub struct SessionSecrets {
    scope: SessionCredentialScope,
    leases: Vec<CredentialLease>,
}

impl SessionSecrets {
    pub fn new(
        scope: SessionCredentialScope,
        leases: Vec<CredentialLease>,
    ) -> Result<Self, SecretError> {
        if leases.len() > 128 {
            return Err(SecretError::Invalid);
        }
        if leases
            .iter()
            .filter(|lease| lease.purpose == CredentialPurpose::HarnessAuthFile)
            .count()
            > 1
        {
            return Err(SecretError::EnvironmentConflict);
        }
        let mut names = BTreeSet::new();
        for lease in &leases {
            lease.ensure_valid().map_err(|_| SecretError::Invalid)?;
            let is_file = lease.purpose == CredentialPurpose::HarnessAuthFile;
            let is_bedrock = is_bedrock_lease(lease);
            if (!is_file && lease.purpose != CredentialPurpose::HarnessEnvironment)
                || (is_file
                    && (lease.environment_name != "HARNESS_AUTH_FILE"
                        || lease.recipient != scope.harness.to_string()
                        || matches!(
                            scope.harness,
                            gatehouse_wire::HarnessKind::OpenCode
                                | gatehouse_wire::HarnessKind::Antigravity
                                | gatehouse_wire::HarnessKind::Acp
                        )))
                || (is_bedrock
                    && (lease.recipient != "provider"
                        || scope.harness != gatehouse_wire::HarnessKind::Claude))
                || !names.insert(&lease.environment_name)
                || lease.actor_id != scope.actor_id
                || lease.session_id != scope.session_id
                || lease.orchestrator_id != scope.orchestrator_id
                || lease.profile_id != scope.profile_id
                || lease.harness != scope.harness
            {
                return Err(SecretError::Denied);
            }
        }
        Ok(Self { scope, leases })
    }

    pub fn ensure_assignment(
        &self,
        envelope: &gatehouse_wire::StartSessionEnvelope,
    ) -> Result<(), SecretError> {
        envelope.ensure_valid().map_err(|_| SecretError::Invalid)?;
        if self.scope.actor_id != envelope.actor_id
            || self.scope.actor_id != envelope.request.owner_id
            || self.scope.session_id != envelope.request.session_id
            || self.scope.profile_id != envelope.request.profile_id
            || self.scope.harness != envelope.request.harness
        {
            return Err(SecretError::Denied);
        }
        Ok(())
    }

    /// Redeem atomically at launch. No values are retained on this session object.
    pub fn apply_to(
        &self,
        broker: &dyn CredentialBroker,
        spec: &mut LaunchSpec,
        now: u64,
    ) -> Result<(), SecretError> {
        let _ = self.apply_to_tracked(broker, spec, now)?;
        Ok(())
    }

    /// Redeem atomically and return launch-time snapshot metadata if a native auth file was staged.
    pub fn apply_to_tracked(
        &self,
        broker: &dyn CredentialBroker,
        spec: &mut LaunchSpec,
        now: u64,
    ) -> Result<Option<StagedAuthSnapshot>, SecretError> {
        let mut environment = spec.environment.clone();
        let mut auth_files = spec.auth_files.clone();
        let mut staged_auth = None;
        for lease in &self.leases {
            if now >= lease.expires_at_unix_seconds {
                return Err(SecretError::Expired);
            }
            if environment
                .iter()
                .any(|(name, _)| name == lease.environment_name)
            {
                return Err(SecretError::EnvironmentConflict);
            }
            let value = broker.redeem(lease, &self.scope, now)?;
            if value.expose_secret().is_empty() || value.expose_secret().len() > 65_536 {
                return Err(SecretError::Invalid);
            }
            if lease.purpose == CredentialPurpose::HarnessAuthFile {
                if !auth_files.is_empty() {
                    return Err(SecretError::EnvironmentConflict);
                }
                let file = orch_runtime::HarnessAuthFile {
                    harness: lease.harness,
                    content: value,
                };
                file.ensure_valid().map_err(|_| SecretError::Invalid)?;
                staged_auth = Some(StagedAuthSnapshot {
                    credential_id: lease.credential_id.clone(),
                    expected_version: lease.version,
                    harness: lease.harness,
                    initial_digest: orch_runtime::auth_file_digest(&file.content),
                });
                auth_files.push(file);
            } else if is_bedrock_lease(lease) {
                apply_bedrock_lease(lease, &value, &mut environment)?;
            } else {
                environment
                    .insert_secret(&lease.environment_name, value.expose_secret())
                    .map_err(|_| SecretError::Invalid)?;
            }
        }
        if environment.len() > 512 {
            return Err(SecretError::Invalid);
        }
        ensure_coherent_provider_env(&environment, &auth_files)?;
        spec.auth_files = auth_files;
        spec.environment = environment;
        Ok(staged_auth)
    }

    pub fn ensure_current(
        &self,
        broker: &dyn CredentialBroker,
        now: u64,
    ) -> Result<(), SecretError> {
        for lease in &self.leases {
            broker.redeem(lease, &self.scope, now)?;
        }
        Ok(())
    }
}
