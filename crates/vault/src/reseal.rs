use crate::{Vault, VaultError, model::StoredCredential, state::ensure_identity};
use gatehouse_store::{Document, StoreError};

/// What one reseal pass did, by credential row key; values never appear here.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ResealOutcome {
    pub resealed: Vec<String>,
    /// Unreadable rows, rows whose policy names another key, and rows a writer changed first.
    pub skipped: Vec<String>,
    /// Rows whose sealed value does not open; they fail on use as they did before.
    pub failed: Vec<String>,
}

impl Vault {
    /// Keys of the rows still under the legacy binding, which a reseal would rewrite.
    pub async fn legacy_credential_ids(&self) -> Result<Vec<String>, VaultError> {
        Ok(self
            .credential_rows()
            .await?
            .into_iter()
            .filter(|row| row.value.get("associated_data").is_none())
            .map(|row| row.id)
            .collect())
    }

    /// Moves every row sealed before 0.6.0 to the document binding, one compare-and-set write
    /// each under the key it was read from, so a crash or a second server converges.
    pub async fn reseal_legacy_credentials(&self) -> Result<ResealOutcome, VaultError> {
        let mut outcome = ResealOutcome::default();
        for row in self.credential_rows().await? {
            let Ok(stored) = serde_json::from_value::<StoredCredential>(row.value) else {
                outcome.skipped.push(row.id);
                continue;
            };
            if !stored.is_legacy() {
                continue;
            }
            // `save` writes under the policy's id, so a row filed under another key is left alone.
            if ensure_identity(&stored, &row.id).is_err() {
                outcome.skipped.push(row.id);
                continue;
            }
            let Ok(resealed) = stored.reseal(&self.key) else {
                outcome.failed.push(row.id);
                continue;
            };
            match self.save(Some(row.revision), resealed).await {
                Ok(_) => outcome.resealed.push(row.id),
                Err(VaultError::Store(StoreError::Conflict)) => outcome.skipped.push(row.id),
                Err(error) => return Err(error),
            }
        }
        Ok(outcome)
    }

    async fn credential_rows(&self) -> Result<Vec<Document>, VaultError> {
        let mut rows = Vec::new();
        let mut after = None;
        loop {
            let page = self
                .store
                .list_page("credentials", after.as_deref(), 100)
                .await?;
            rows.extend(page.documents);
            after = page.next;
            if after.is_none() {
                return Ok(rows);
            }
        }
    }
}
