use gatehouse_store::Change;
use mochiba_checkpoint::{ArchiveManifest, ArchiveParts, CHECKPOINT_CHUNK_BYTES, PackedWorkspace};
use mochiba_state::{Gatehouse, ServerError, service::change};
use serde::Deserialize;
use std::future::Future;

#[derive(Deserialize)]
#[serde(untagged)]
enum StoredArchive {
    Inline(PackedWorkspace),
    Parts(ArchiveManifest),
}

pub(super) fn blob_changes(
    key: &str,
    archive: &PackedWorkspace,
) -> Result<Vec<Change>, ServerError> {
    let manifest = ArchiveManifest {
        sha256: key.into(),
        encoded_bytes: archive.encoded_bytes().len(),
    };
    if !manifest.is_valid() {
        return Err(ServerError::Invalid);
    }
    if manifest.chunk_count() == 1 {
        return Ok(vec![change("checkpoint_blobs", key, None, archive)?]);
    }
    let mut changes = vec![change("checkpoint_blobs", key, None, &manifest)?];
    for (index, chunk) in archive
        .encoded_bytes()
        .chunks(CHECKPOINT_CHUNK_BYTES)
        .enumerate()
    {
        let part = std::str::from_utf8(chunk).map_err(|_| ServerError::Invalid)?;
        changes.push(change(
            "checkpoint_blob_parts",
            &format!("{key}-{index}"),
            None,
            &part,
        )?);
    }
    Ok(changes)
}

pub trait ConversationCheckpointsArchive {
    fn checkpoint_archive(
        &self,
        key: &str,
    ) -> impl Future<Output = Result<PackedWorkspace, ServerError>> + Send;
}

impl ConversationCheckpointsArchive for Gatehouse {
    async fn checkpoint_archive(&self, key: &str) -> Result<PackedWorkspace, ServerError> {
        match stored_archive(self, key).await? {
            StoredArchive::Inline(workspace) => Ok(workspace),
            StoredArchive::Parts(manifest) => {
                let count = manifest.chunk_count();
                let mut parts = ArchiveParts::new(manifest).map_err(|_| ServerError::Invalid)?;
                for index in 0..count {
                    let (_, chunk): (_, String) = self
                        .document("checkpoint_blob_parts", &format!("{key}-{index}"))
                        .await?;
                    parts
                        .push(index, chunk.as_bytes())
                        .map_err(|_| ServerError::Invalid)?;
                }
                parts.finish().map_err(|_| ServerError::Invalid)
            }
        }
    }
}
async fn stored_archive(server: &Gatehouse, key: &str) -> Result<StoredArchive, ServerError> {
    let (_, archive): (_, StoredArchive) = server.document("checkpoint_blobs", key).await?;
    let manifest = match &archive {
        StoredArchive::Inline(workspace) => workspace.manifest(),
        StoredArchive::Parts(manifest) => manifest.clone(),
    };
    if !manifest.is_valid() || manifest.sha256 != key {
        return Err(ServerError::Invalid);
    }
    Ok(archive)
}

pub(super) async fn checkpoint_archive_manifest(
    server: &Gatehouse,
    key: &str,
) -> Result<ArchiveManifest, ServerError> {
    match stored_archive(server, key).await? {
        StoredArchive::Inline(workspace) => Ok(workspace.manifest()),
        StoredArchive::Parts(manifest) => Ok(manifest),
    }
}
