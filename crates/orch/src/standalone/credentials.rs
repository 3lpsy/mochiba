use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use gatehouse_wire::{
    CredentialLease, CredentialPurpose, EnsureValid, HarnessKind, StartSessionEnvelope,
};
use orch_runtime::SecretString;
use orch_secrets::{CredentialBroker, SecretError, SessionCredentialScope, SessionSecrets};

pub(super) struct StandaloneCredentials {
    pub broker: Arc<dyn CredentialBroker>,
    pub secrets: SessionSecrets,
}

pub(super) fn session_credentials(
    envelope: &StartSessionEnvelope,
    names: &[String],
) -> Result<Option<StandaloneCredentials>, SecretError> {
    session_credentials_from(envelope, names, |name| std::env::var(name).ok())
}

pub(super) fn session_credentials_from(
    envelope: &StartSessionEnvelope,
    names: &[String],
    read: impl Fn(&str) -> Option<String>,
) -> Result<Option<StandaloneCredentials>, SecretError> {
    envelope.ensure_valid().map_err(|_| SecretError::Invalid)?;
    if names.is_empty() {
        return Ok(None);
    }
    if names.len() > 8 || names.iter().collect::<BTreeSet<_>>().len() != names.len() {
        return Err(SecretError::Invalid);
    }
    let allowed: Option<&[&str]> = match envelope.request.harness {
        HarnessKind::Acp => None,
        HarnessKind::Antigravity => Some(&["GEMINI_API_KEY"]),
        HarnessKind::Claude => Some(&["ANTHROPIC_API_KEY"]),
        HarnessKind::Codex => Some(&["OPENAI_API_KEY", "CODEX_API_KEY"]),
        HarnessKind::OpenCode => Some(&[
            "LITELLM_API_KEY",
            "OPENCODE_API_KEY",
            "OPENAI_API_KEY",
            "ANTHROPIC_API_KEY",
            "GOOGLE_GENERATIVE_AI_API_KEY",
            "GROQ_API_KEY",
        ]),
    };
    let scope = SessionCredentialScope {
        actor_id: envelope.actor_id,
        session_id: envelope.request.session_id,
        orchestrator_id: "standalone".into(),
        profile_id: envelope.request.profile_id,
        harness: envelope.request.harness,
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| SecretError::Unavailable)?
        .as_secs();
    let expires = now.checked_add(86_400).ok_or(SecretError::Invalid)?;
    let mut leases = Vec::new();
    let mut values = BTreeMap::new();
    for name in names {
        let permitted = match allowed {
            Some(list) => list.contains(&name.as_str()),
            None => {
                gatehouse_wire::is_valid_portable_env_name(name)
                    && !gatehouse_wire::is_reserved_runtime_env_name(name)
            }
        };
        if !permitted {
            return Err(SecretError::Denied);
        }
        let value = read(name)
            .map(SecretString::new)
            .ok_or(SecretError::Unavailable)?;
        if value.expose_secret().is_empty()
            || value.expose_secret().len() > 65_536
            || value.expose_secret().contains('\0')
        {
            return Err(SecretError::Invalid);
        }
        let lease = CredentialLease {
            credential_id: format!("standalone-{name}"),
            version: 1,
            actor_id: scope.actor_id,
            session_id: scope.session_id,
            orchestrator_id: scope.orchestrator_id.clone(),
            profile_id: scope.profile_id,
            harness: scope.harness,
            environment_name: name.clone(),
            purpose: CredentialPurpose::HarnessEnvironment,
            recipient: scope.harness.to_string(),
            expires_at_unix_seconds: expires,
        };
        values.insert(lease.credential_id.clone(), (lease.clone(), value));
        leases.push(lease);
    }
    let secrets = SessionSecrets::new(scope.clone(), leases)?;
    Ok(Some(StandaloneCredentials {
        broker: Arc::new(StandaloneBroker { scope, values }),
        secrets,
    }))
}

struct StandaloneBroker {
    scope: SessionCredentialScope,
    values: BTreeMap<String, (CredentialLease, SecretString)>,
}

impl CredentialBroker for StandaloneBroker {
    fn redeem(
        &self,
        lease: &CredentialLease,
        scope: &SessionCredentialScope,
        now: u64,
    ) -> Result<SecretString, SecretError> {
        let (issued, value) = self
            .values
            .get(&lease.credential_id)
            .ok_or(SecretError::Denied)?;
        if issued != lease || scope != &self.scope {
            return Err(SecretError::Denied);
        }
        if now >= lease.expires_at_unix_seconds {
            return Err(SecretError::Expired);
        }
        Ok(value.clone())
    }
}
