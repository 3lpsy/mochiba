use std::collections::BTreeMap;

use gatehouse_wire::{AssetKind, CachedSkill, SkillDefinition};
use mochiba_state::{Gatehouse, ServerError, Versioned};

use crate::{
    blobs,
    catalog::{compute_bundle_sha256, effective_file_digests, save_versioned},
};

/// Reuse retained cache blobs for metadata-only edits even if the latest refetch failed.
pub(crate) fn is_cache_reusable(previous: &CachedSkill, definition: &SkillDefinition) -> bool {
    previous.definition.source == definition.source
        && previous.definition.credential_id == definition.credential_id
        && previous.definition.kind == definition.kind
        && previous.definition.target == definition.target
}

pub(crate) async fn reuse_cached_skill(
    server: &Gatehouse,
    revision: Option<u64>,
    definition: SkillDefinition,
    mut previous: CachedSkill,
) -> Result<Versioned<CachedSkill>, ServerError> {
    if definition.kind == AssetKind::Plugin && !definition.is_approved {
        return Err(ServerError::Invalid);
    }
    let digests = effective_file_digests(&previous)?;
    if digests.is_empty()
        || (definition.kind == AssetKind::Skill && !digests.contains_key("SKILL.md"))
    {
        return Err(ServerError::Invalid);
    }
    let effective_sha = compute_bundle_sha256(&digests);
    if let Some(expected) = &definition.expected_sha256
        && !effective_sha.eq_ignore_ascii_case(expected)
    {
        return Err(ServerError::Invalid);
    }
    if !blobs::is_blobs_present(&server.store, &digests).await? {
        // Migrate legacy inline `files` or `content` into chunked blobs if still present.
        let mut migrated = BTreeMap::new();
        for (locator, meta) in &digests {
            let bytes = blobs::load_skill_blob(&server.store, &previous, locator, &meta.sha256)
                .await?
                .ok_or(ServerError::Invalid)?;
            migrated.insert(locator.clone(), bytes);
        }
        blobs::store_blobs(&server.store, &migrated).await?;
    }
    previous.definition = definition;
    previous.file_digests = digests;
    previous.files = BTreeMap::new();
    previous.sha256 = effective_sha;
    save_versioned(server, revision, previous).await
}
