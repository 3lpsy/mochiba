use crate::{ServerConfig, start::StartStep};
use gatehouse_store::Store;
use gatehouse_vault::Vault;
use mochiba_backup::{BACKUPS_DIR, PRE_RESEAL_FILE};
use mochiba_state::ServerError;

/// Reseals credentials an earlier version sealed. A reseal cannot be undone by running the old
/// binary, so on SQLite the first write waits for a copy the old version opens.
pub(crate) async fn reseal_credentials(
    vault: &Vault,
    store: &Store,
    config: &ServerConfig,
) -> Result<(), ServerError> {
    let legacy = vault
        .legacy_credential_ids()
        .await
        .inspect_err(StartStep::CredentialReseal.failed())
        .map_err(|_| ServerError::Unavailable)?;
    if legacy.is_empty() {
        return Ok(());
    }
    if config.database_url.starts_with("sqlite:") {
        let written = mochiba_backup::write_once(store, &config.data_dir, PRE_RESEAL_FILE)
            .await
            .inspect_err(StartStep::PreResealCopy.failed())
            .map_err(|_| ServerError::Unavailable)?;
        let path = config.data_dir.join(BACKUPS_DIR).join(PRE_RESEAL_FILE);
        // An existing copy is never replaced: it holds the rows as the old version wrote them.
        tracing::info!(path = %path.display(), bytes = ?written, is_new = written.is_some(), "pre-reseal copy in place");
    } else {
        tracing::warn!(
            legacy = legacy.len(),
            "resealing credentials without a copy: the rollback to 0.5 is a database dump taken before this start"
        );
    }
    let outcome = vault
        .reseal_legacy_credentials()
        .await
        .inspect_err(StartStep::CredentialReseal.failed())
        .map_err(|_| ServerError::Unavailable)?;
    tracing::info!(
        resealed = outcome.resealed.len(),
        skipped = outcome.skipped.len(),
        failed = outcome.failed.len(),
        skipped_ids = ?outcome.skipped,
        failed_ids = ?outcome.failed,
        "legacy credentials resealed"
    );
    Ok(())
}
