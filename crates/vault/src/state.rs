use crate::{
    Access, VaultError,
    crypto::MasterKey,
    model::{SecretPolicy, StoredCredential},
};
use gatehouse_store::{Change, Store};
use gatehouse_wire::CredentialOwner;
use mochiba_private_files::{FileCheck, FileRefusal};
use orch_runtime::SecretString;
use std::{
    collections::BTreeSet,
    path::Path,
    sync::{Arc, atomic::AtomicU64},
};

const REVOCATION_BROADCAST_CAPACITY: usize = 256;

/// Notification emitted when a credential or its authorization grants change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialRevocationNotice {
    pub credential_id: String,
    pub reason: String,
}

#[derive(Clone)]
pub struct Vault {
    pub(crate) store: Store,
    pub(crate) providers: Arc<secret_providers::SecretProviders>,
    pub(crate) key: Arc<MasterKey>,
    pub(crate) lock: Arc<tokio::sync::Mutex<()>>,
    pub(crate) audit_sequence: Arc<AtomicU64>,
    pub(crate) audited_asset_deliveries:
        Arc<std::sync::Mutex<BTreeSet<(gatehouse_wire::SessionId, String, u64)>>>,
    pub(crate) revocations: tokio::sync::broadcast::Sender<CredentialRevocationNotice>,
}

impl Vault {
    pub async fn open(store: Store, key_path: &Path) -> Result<Self, VaultError> {
        let configuration = store.get("vault_configuration", "master").await?;
        // A database that recorded a key must never get a fresh one: its secrets would be lost.
        if configuration.is_some() && !key_path.exists() {
            return Err(FileRefusal::new(key_path, FileCheck::Missing).into());
        }
        let path = key_path.to_owned();
        let key = tokio::task::spawn_blocking(move || MasterKey::open(&path))
            .await
            .map_err(|_| {
                FileRefusal::io(key_path, "open", &std::io::ErrorKind::Interrupted.into())
            })??;
        let fingerprint = key.fingerprint();
        if let Some(configuration) = configuration {
            if configuration
                .value
                .get("fingerprint")
                .and_then(serde_json::Value::as_str)
                != Some(&fingerprint)
            {
                return Err(VaultError::KeyMismatch);
            }
        } else {
            store
                .apply(vec![Change {
                    kind: "vault_configuration".into(),
                    id: "master".into(),
                    expected_revision: None,
                    value: Some(serde_json::json!({"fingerprint":fingerprint})),
                }])
                .await?;
        }
        let (revocations, _) = tokio::sync::broadcast::channel(REVOCATION_BROADCAST_CAPACITY);
        Ok(Self {
            store,
            providers: Arc::default(),
            key: Arc::new(key),
            lock: Arc::new(tokio::sync::Mutex::new(())),
            audit_sequence: Arc::new(AtomicU64::new(0)),
            audited_asset_deliveries: Arc::default(),
            revocations,
        })
    }

    /// Subscribes to live credential revocation and grant-change notices.
    pub fn subscribe_revocations(
        &self,
    ) -> tokio::sync::broadcast::Receiver<CredentialRevocationNotice> {
        self.revocations.subscribe()
    }

    pub(crate) fn notify_revocation(
        &self,
        credential_id: impl Into<String>,
        reason: impl Into<String>,
    ) {
        let _ = self.revocations.send(CredentialRevocationNotice {
            credential_id: credential_id.into(),
            reason: reason.into(),
        });
    }

    pub(crate) async fn load(&self, id: &str) -> Result<(u64, StoredCredential), VaultError> {
        crate::validation::ensure_id(id)?;
        let document = self
            .store
            .get("credentials", id)
            .await?
            .ok_or(VaultError::Missing)?;
        let stored: StoredCredential = serde_json::from_value(document.value)?;
        ensure_identity(&stored, id)?;
        Ok((document.revision, stored))
    }

    pub(crate) async fn ensure_admin(&self, access: Access) -> Result<(), VaultError> {
        let user = self.user(access.actor_id).await?;
        if access.is_admin && user.principal.is_admin {
            Ok(())
        } else {
            Err(VaultError::Denied)
        }
    }

    pub(crate) async fn ensure_manage(
        &self,
        access: Access,
        owner: &CredentialOwner,
    ) -> Result<(), VaultError> {
        let user = self.user(access.actor_id).await?;
        match owner {
            CredentialOwner::User(actor) if *actor == access.actor_id => Ok(()),
            CredentialOwner::Server if access.is_admin && user.principal.is_admin => Ok(()),
            _ => Err(VaultError::Denied),
        }
    }

    pub(crate) fn encrypt(
        &self,
        policy: SecretPolicy,
        secret: &SecretString,
    ) -> Result<StoredCredential, VaultError> {
        StoredCredential::seal(&self.key, policy, secret)
    }

    pub(crate) fn decrypt(&self, stored: &StoredCredential) -> Result<SecretString, VaultError> {
        stored.open(&self.key)
    }

    pub(crate) async fn save(
        &self,
        previous: Option<u64>,
        stored: StoredCredential,
    ) -> Result<crate::CredentialRecord, VaultError> {
        let id = stored.policy().metadata.id.clone();
        let changes = self
            .store
            .apply(vec![Change {
                kind: "credentials".into(),
                id,
                expected_revision: previous,
                value: Some(serde_json::to_value(&stored)?),
            }])
            .await?;
        Ok(stored.record(changes[0].revision.ok_or(VaultError::Conflict)?))
    }
}

/// A row is read only under its own key, with valid metadata and a written version.
pub(crate) fn ensure_identity(stored: &StoredCredential, id: &str) -> Result<(), VaultError> {
    stored.policy().metadata.ensure_valid()?;
    if stored.policy().metadata.id != id || stored.policy().version == 0 {
        return Err(VaultError::Invalid("invalid stored identity"));
    }
    Ok(())
}

pub(crate) fn now() -> Result<u64, VaultError> {
    Ok(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| VaultError::Invalid("invalid clock"))?
        .as_secs())
}

pub(crate) fn now_millis() -> Result<u128, VaultError> {
    Ok(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| VaultError::Invalid("invalid clock"))?
        .as_millis())
}
