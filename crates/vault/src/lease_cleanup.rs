use crate::{Vault, VaultError};
use gatehouse_store::Change;
use gatehouse_wire::CredentialLease;

pub const EXPIRED_LEASE_GRACE_SECONDS: u64 = 300;
pub(crate) const LEASE_KIND: &str = "credential_leases";
const MAX_SWEEP_BATCH: usize = 100;

impl Vault {
    /// Removes expired credential leases past the grace window and purges their tombstones.
    pub async fn sweep_expired_leases(&self) -> Result<usize, VaultError> {
        let now = crate::state::now()?;
        self.sweep_expired_leases_at(now, EXPIRED_LEASE_GRACE_SECONDS, MAX_SWEEP_BATCH)
            .await
    }

    pub async fn sweep_expired_leases_at(
        &self,
        now: u64,
        grace_seconds: u64,
        max_deletes: usize,
    ) -> Result<usize, VaultError> {
        let _guard = self.lock.lock().await;
        self.sweep_expired_leases_locked(now, grace_seconds, max_deletes)
            .await
    }

    pub(crate) async fn sweep_expired_leases_locked(
        &self,
        now: u64,
        grace_seconds: u64,
        max_deletes: usize,
    ) -> Result<usize, VaultError> {
        if max_deletes == 0 {
            return Ok(0);
        }
        let mut candidates = Vec::new();
        let mut after = None;
        loop {
            let page = self
                .store
                .list_page(LEASE_KIND, after.as_deref(), 200)
                .await?;
            for document in page.documents {
                let expired = serde_json::from_value::<CredentialLease>(document.value)
                    .map_or(true, |lease| {
                        lease.expires_at_unix_seconds.saturating_add(grace_seconds) <= now
                    });
                if expired {
                    candidates.push((document.id, document.revision));
                    if candidates.len() >= max_deletes {
                        break;
                    }
                }
            }
            if candidates.len() >= max_deletes || page.next.is_none() {
                break;
            }
            after = page.next;
        }
        let deleted = self.delete_lease_batch(&candidates).await?;
        if deleted > 0 {
            let _ = self
                .store
                .purge_deleted(LEASE_KIND, u64::try_from(deleted).unwrap_or(1000).min(1000))
                .await;
        }
        Ok(deleted)
    }

    pub(crate) async fn delete_lease_batch(
        &self,
        pairs: &[(String, u64)],
    ) -> Result<usize, VaultError> {
        let mut deleted = 0;
        for chunk in pairs.chunks(MAX_SWEEP_BATCH) {
            let changes = chunk
                .iter()
                .map(|(id, revision)| Change {
                    kind: LEASE_KIND.into(),
                    id: id.clone(),
                    expected_revision: Some(*revision),
                    value: None,
                })
                .collect();
            self.store.apply(changes).await?;
            deleted += chunk.len();
        }
        Ok(deleted)
    }
}
