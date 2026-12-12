use std::collections::BTreeMap;

use gatehouse_wire::{
    AssetFetchStatus, AssetKind, CachedAssetFile, CachedSkill, MAX_ASSET_BYTES, SkillDefinition,
};
use mochiba_state::{
    Gatehouse, ServerError, Versioned,
    service::{change, digest, now},
};
use sha2::{Digest, Sha256};

use crate::{
    blobs,
    fetch::{FetchFailure, FetchedAsset},
};

const MAX_PREVIEW_BYTES: usize = 64 * 1024;

/// Single-file digest equals raw file SHA-256; multi-file uses canonical sorted path+digest lines.
pub(crate) fn compute_bundle_sha256(file_digests: &BTreeMap<String, CachedAssetFile>) -> String {
    if file_digests.len() == 1
        && let Some(only) = file_digests.values().next()
    {
        return only.sha256.clone();
    }
    let mut hasher = Sha256::new();
    for (path, file) in file_digests {
        hasher.update(path.as_bytes());
        hasher.update([0]);
        hasher.update(file.sha256.as_bytes());
        hasher.update(b"\n");
    }
    hex::encode(hasher.finalize())
}

pub(crate) fn build_preview(kind: AssetKind, files: &BTreeMap<String, Vec<u8>>) -> (String, bool) {
    let raw = if kind == AssetKind::Skill {
        files.get("SKILL.md")
    } else if files.len() == 1 {
        files.values().next()
    } else {
        None
    };
    let Some(bytes) = raw else {
        return (String::new(), false);
    };
    let Ok(text) = std::str::from_utf8(bytes) else {
        return (String::new(), false);
    };
    if text.contains('\0') {
        return (String::new(), false);
    }
    if text.len() <= MAX_PREVIEW_BYTES {
        return (text.to_owned(), false);
    }
    let mut end = MAX_PREVIEW_BYTES;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (text[..end].to_owned(), true)
}

pub(crate) fn resolve_target(definition: &SkillDefinition, locator: &str) -> String {
    if definition.kind == AssetKind::Skill {
        return match &definition.target {
            Some(target) if target == "SKILL.md" => locator.to_owned(),
            Some(target) => {
                let prefix = target
                    .strip_suffix("/SKILL.md")
                    .unwrap_or(target)
                    .trim_end_matches('/');
                format!("{prefix}/{locator}")
            }
            None => format!("{}/{locator}", definition.id),
        };
    }
    let base = definition.target.as_deref().unwrap_or(locator);
    if locator == base {
        base.to_owned()
    } else {
        format!("{}/{locator}", base.trim_end_matches('/'))
    }
}

pub(crate) fn effective_file_digests(
    skill: &CachedSkill,
) -> Result<BTreeMap<String, CachedAssetFile>, ServerError> {
    if !skill.file_digests.is_empty() {
        return Ok(skill.file_digests.clone());
    }
    if !skill.files.is_empty() {
        let mut map = BTreeMap::new();
        for (path, bytes) in &skill.files {
            if bytes.len() > MAX_ASSET_BYTES {
                return Err(ServerError::Invalid);
            }
            let size_bytes = u64::try_from(bytes.len()).map_err(|_| ServerError::Invalid)?;
            map.insert(
                path.clone(),
                CachedAssetFile {
                    sha256: digest(bytes),
                    size_bytes,
                },
            );
        }
        return Ok(map);
    }
    if !skill.content.is_empty() {
        let bytes = skill.content.as_bytes();
        let size_bytes = u64::try_from(bytes.len()).map_err(|_| ServerError::Invalid)?;
        return Ok([(
            "SKILL.md".into(),
            CachedAssetFile {
                sha256: digest(bytes),
                size_bytes,
            },
        )]
        .into());
    }
    Ok(BTreeMap::new())
}

pub(crate) fn file_digests_from_bytes(
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<BTreeMap<String, CachedAssetFile>, ServerError> {
    let mut digests = BTreeMap::new();
    for (path, bytes) in files {
        if bytes.len() > MAX_ASSET_BYTES {
            return Err(ServerError::Invalid);
        }
        let size_bytes = u64::try_from(bytes.len()).map_err(|_| ServerError::Invalid)?;
        digests.insert(
            path.clone(),
            CachedAssetFile {
                sha256: digest(bytes),
                size_bytes,
            },
        );
    }
    Ok(digests)
}

pub(crate) fn build_cached_skill(
    definition: SkillDefinition,
    fetched: &FetchedAsset,
    file_digests: BTreeMap<String, CachedAssetFile>,
    sha256: String,
) -> CachedSkill {
    let (content, is_content_truncated) = build_preview(definition.kind, &fetched.files);
    CachedSkill {
        definition,
        content,
        is_content_truncated,
        file_digests,
        files: BTreeMap::new(),
        sha256,
        fetched_at: now(),
        last_fetch_status: AssetFetchStatus::Ok,
        resolved_revision: fetched.resolved_revision.clone(),
    }
}

pub(crate) async fn persist_fetched_skill(
    server: &Gatehouse,
    revision: Option<u64>,
    definition: SkillDefinition,
    fetched: FetchedAsset,
) -> Result<Versioned<CachedSkill>, ServerError> {
    if definition.kind == AssetKind::Plugin && !definition.is_approved {
        return Err(ServerError::Invalid);
    }
    let preview_digests = file_digests_from_bytes(&fetched.files)?;
    let sha256 = compute_bundle_sha256(&preview_digests);
    if let Some(expected) = &definition.expected_sha256
        && !sha256.eq_ignore_ascii_case(expected)
    {
        return Err(ServerError::Invalid);
    }
    let file_digests = blobs::store_blobs(&server.store, &fetched.files).await?;
    let skill = build_cached_skill(definition, &fetched, file_digests, sha256);
    save_versioned(server, revision, skill).await
}

pub(crate) async fn save_versioned(
    server: &Gatehouse,
    revision: Option<u64>,
    skill: CachedSkill,
) -> Result<Versioned<CachedSkill>, ServerError> {
    let applied = server
        .store
        .apply(vec![change(
            "skills",
            &skill.definition.id,
            revision,
            &skill,
        )?])
        .await?;
    server.changed.notify_waiters();
    let new_revision = applied
        .first()
        .and_then(|entry| entry.revision)
        .ok_or(ServerError::Unavailable)?;
    tracing::info!(
        target: "gatehouse_server::skills::service",
        skill_id = skill.definition.id,
        version = skill.sha256,
        "skill cache saved"
    );
    Ok(Versioned {
        revision: new_revision,
        value: skill,
    })
}

pub(crate) async fn record_fetch_failure(
    server: &Gatehouse,
    id: &str,
    revision: u64,
    mut skill: CachedSkill,
    failure: FetchFailure,
) {
    skill.last_fetch_status = AssetFetchStatus::Failed {
        attempted_at: now(),
        code: failure.code.into(),
        message: failure.message.into(),
    };
    let _ = server.save("skills", id, Some(revision), &skill).await;
}
