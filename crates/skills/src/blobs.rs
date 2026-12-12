use std::collections::{BTreeMap, BTreeSet};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use gatehouse_store::{Change, Store, StoreError};
use gatehouse_wire::{CachedAssetFile, CachedSkill, MAX_ASSET_BYTES};
use mochiba_state::{ServerError, service::digest};
use serde::{Deserialize, Serialize};

pub const BLOB_KIND: &str = "asset_blobs";
pub const BLOB_CHUNK_BYTES: usize = 512 * 1024;
const MAX_BATCH_CHANGES: usize = 64;
const MAX_BATCH_RAW_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BlobManifest {
    size_bytes: u64,
    chunk_count: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BlobChunk {
    data_b64: String,
}

/// Persist file payloads as chunked content-addressed documents in `"asset_blobs"`.
pub async fn store_blobs(
    store: &Store,
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<BTreeMap<String, CachedAssetFile>, ServerError> {
    let mut digests = BTreeMap::new();
    let mut queued = BTreeSet::new();
    let mut batch: Vec<Change> = Vec::new();
    let mut batch_raw_bytes = 0_usize;

    for (path, bytes) in files {
        if bytes.len() > MAX_ASSET_BYTES {
            return Err(ServerError::Invalid);
        }
        let sha256 = digest(bytes);
        let size_bytes = u64::try_from(bytes.len()).map_err(|_| ServerError::Invalid)?;
        digests.insert(
            path.clone(),
            CachedAssetFile {
                sha256: sha256.clone(),
                size_bytes,
            },
        );
        if !queued.insert(sha256.clone()) || store.get(BLOB_KIND, &sha256).await?.is_some() {
            continue;
        }
        let chunk_count = chunk_count_for(bytes.len())?;
        let needed_changes = 1 + usize::from(chunk_count);
        if !batch.is_empty()
            && (batch.len() + needed_changes > MAX_BATCH_CHANGES
                || batch_raw_bytes + bytes.len() > MAX_BATCH_RAW_BYTES)
        {
            apply_blob_batch(store, std::mem::take(&mut batch)).await?;
            batch_raw_bytes = 0;
        }
        append_blob_changes(&mut batch, &sha256, bytes, size_bytes, chunk_count)?;
        batch_raw_bytes += bytes.len();
    }
    if !batch.is_empty() {
        apply_blob_batch(store, batch).await?;
    }
    Ok(digests)
}

/// Reassemble and SHA-256 verify a single content-addressed blob from `"asset_blobs"`.
pub async fn load_blob(store: &Store, sha256: &str) -> Result<Option<Vec<u8>>, ServerError> {
    if !is_sha256_hex(sha256) {
        return Err(ServerError::Invalid);
    }
    let sha256 = sha256.to_ascii_lowercase();
    let Some(doc) = store.get(BLOB_KIND, &sha256).await? else {
        return Ok(None);
    };
    let manifest: BlobManifest =
        serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
    let size = usize::try_from(manifest.size_bytes).map_err(|_| ServerError::Unavailable)?;
    if size > MAX_ASSET_BYTES || manifest.chunk_count != chunk_count_for(size)? {
        return Err(ServerError::Unavailable);
    }
    let mut bytes = Vec::with_capacity(size);
    for idx in 0..manifest.chunk_count {
        let chunk_doc = store
            .get(BLOB_KIND, &format!("{sha256}:{idx}"))
            .await?
            .ok_or(ServerError::Unavailable)?;
        let chunk: BlobChunk =
            serde_json::from_value(chunk_doc.value).map_err(|_| ServerError::Unavailable)?;
        let decoded = STANDARD
            .decode(&chunk.data_b64)
            .map_err(|_| ServerError::Unavailable)?;
        if bytes.len().saturating_add(decoded.len()) > size {
            return Err(ServerError::Unavailable);
        }
        bytes.extend_from_slice(&decoded);
    }
    if bytes.len() != size || !digest(&bytes).eq_ignore_ascii_case(&sha256) {
        return Err(ServerError::Unavailable);
    }
    Ok(Some(bytes))
}

/// Check that every digest referenced by `file_digests` has a manifest in `"asset_blobs"`.
pub async fn is_blobs_present(
    store: &Store,
    file_digests: &BTreeMap<String, CachedAssetFile>,
) -> Result<bool, ServerError> {
    let mut checked = BTreeSet::new();
    for entry in file_digests.values() {
        if !checked.insert(entry.sha256.as_str()) {
            continue;
        }
        if store.get(BLOB_KIND, &entry.sha256).await?.is_none() {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Load verified bytes for a skill file from `"asset_blobs"`, with read-only legacy fallback.
pub async fn load_skill_blob(
    store: &Store,
    skill: &CachedSkill,
    locator: &str,
    expected_sha256: &str,
) -> Result<Option<Vec<u8>>, ServerError> {
    if let Some(bytes) = load_blob(store, expected_sha256).await? {
        return Ok(Some(bytes));
    }
    let legacy = if let Some(bytes) = skill.files.get(locator) {
        Some(bytes.clone())
    } else if skill.files.is_empty() && locator == "SKILL.md" && !skill.content.is_empty() {
        Some(skill.content.as_bytes().to_vec())
    } else {
        None
    };
    let Some(bytes) = legacy else {
        return Ok(None);
    };
    if bytes.len() > MAX_ASSET_BYTES || !digest(&bytes).eq_ignore_ascii_case(expected_sha256) {
        return Err(ServerError::Unavailable);
    }
    Ok(Some(bytes))
}

fn chunk_count_for(size: usize) -> Result<u8, ServerError> {
    let count = size.div_ceil(BLOB_CHUNK_BYTES);
    u8::try_from(count).map_err(|_| ServerError::Invalid)
}

fn append_blob_changes(
    batch: &mut Vec<Change>,
    sha256: &str,
    bytes: &[u8],
    size_bytes: u64,
    chunk_count: u8,
) -> Result<(), ServerError> {
    for (idx, slice) in bytes.chunks(BLOB_CHUNK_BYTES).enumerate() {
        batch.push(Change {
            kind: BLOB_KIND.into(),
            id: format!("{sha256}:{idx}"),
            expected_revision: None,
            value: Some(
                serde_json::to_value(BlobChunk {
                    data_b64: STANDARD.encode(slice),
                })
                .map_err(|_| ServerError::Invalid)?,
            ),
        });
    }
    batch.push(Change {
        kind: BLOB_KIND.into(),
        id: sha256.to_owned(),
        expected_revision: None,
        value: Some(
            serde_json::to_value(BlobManifest {
                size_bytes,
                chunk_count,
            })
            .map_err(|_| ServerError::Invalid)?,
        ),
    });
    Ok(())
}

async fn apply_blob_batch(store: &Store, changes: Vec<Change>) -> Result<(), ServerError> {
    match store.apply(changes.clone()).await {
        Ok(_) => Ok(()),
        Err(StoreError::Conflict) => {
            // Content-addressed writes are idempotent; retry individually on concurrent insert.
            for change in changes {
                if store.get(&change.kind, &change.id).await?.is_some() {
                    continue;
                }
                match store.apply(vec![change]).await {
                    Ok(_) | Err(StoreError::Conflict) => {}
                    Err(error) => return Err(error.into()),
                }
            }
            Ok(())
        }
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}
