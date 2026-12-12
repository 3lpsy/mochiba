use std::collections::{BTreeMap, BTreeSet};

use gatehouse_wire::{
    AssetKind, AssetRefreshPolicy, CachedSkill, CredentialPurpose, EnsureValid,
    MAX_ASSET_COLLECTION_BYTES, RemoteAssetDescriptor, ResolvedAsset, SessionId,
};
use mochiba_state::{Gatehouse, Profile, ServerError};

use crate::{
    attach::{MAX_PROFILE_ASSETS, MAX_REMOTE_ASSETS},
    blobs,
    catalog::{effective_file_digests, resolve_target},
};

const ASSET_AUTH_ENV: &str = "ASSET_AUTH";

/// Inline and remote catalog assets resolved for one session admission.
#[derive(Debug, Default)]
pub struct ResolvedProfileAssets {
    pub inline_assets: Vec<ResolvedAsset>,
    pub remote_assets: Vec<RemoteAssetDescriptor>,
    pub credential_requests: Vec<gatehouse_vault::LeaseRequest>,
}

/// Assemble inline assets, remote descriptors, and deduplicated `AssetFetch` credential requests.
pub(crate) async fn resolve_profile_assets_for_session(
    server: &Gatehouse,
    profile: &Profile,
    session_id: SessionId,
    prefetched: &BTreeMap<String, CachedSkill>,
) -> Result<ResolvedProfileAssets, ServerError> {
    let mut resolved = ResolvedProfileAssets::default();
    let mut targets = BTreeSet::new();
    let mut total_bytes = 0_usize;
    let mut total_count = profile.assets.len();
    let mut seen_creds = BTreeSet::new();

    for asset in &profile.assets {
        if !targets.insert((asset.placement as u8, asset.target.clone())) {
            return Err(ServerError::Invalid);
        }
        total_bytes = total_bytes
            .checked_add(asset.content.len())
            .ok_or(ServerError::Invalid)?;
    }

    for id in &profile.skill_ids {
        let (_, stored): (_, CachedSkill) = server.document("skills", id).await?;
        if !stored.definition.enabled {
            continue;
        }
        let skill = if stored.definition.source.is_remote()
            && stored.definition.refresh_policy == AssetRefreshPolicy::OnAttach
        {
            let fetched = prefetched.get(id).ok_or(ServerError::Conflict)?;
            // Reject stale prefetches if an admin edited the definition while unlocked.
            if fetched.definition != stored.definition {
                return Err(ServerError::Conflict);
            }
            fetched.clone()
        } else {
            stored
        };
        append_skill_assets(
            server,
            &skill,
            session_id,
            &mut resolved,
            &mut targets,
            &mut seen_creds,
            &mut total_count,
            &mut total_bytes,
        )
        .await?;
    }
    if total_count > MAX_PROFILE_ASSETS
        || resolved.remote_assets.len() > MAX_REMOTE_ASSETS
        || total_bytes > MAX_ASSET_COLLECTION_BYTES
    {
        return Err(ServerError::Invalid);
    }
    Ok(resolved)
}

#[allow(clippy::too_many_arguments)]
async fn append_skill_assets(
    server: &Gatehouse,
    skill: &CachedSkill,
    session_id: SessionId,
    resolved: &mut ResolvedProfileAssets,
    targets: &mut BTreeSet<(u8, String)>,
    seen_creds: &mut BTreeSet<(String, String)>,
    total_count: &mut usize,
    total_bytes: &mut usize,
) -> Result<(), ServerError> {
    if skill.definition.kind == AssetKind::Plugin && !skill.definition.is_approved {
        return Err(ServerError::Invalid);
    }
    let digests = effective_file_digests(skill)?;
    if digests.is_empty() {
        return Err(ServerError::Invalid);
    }
    let revision = skill
        .resolved_revision
        .clone()
        .unwrap_or_else(|| skill.sha256.clone());
    for (locator, meta) in &digests {
        let target = resolve_target(&skill.definition, locator);
        if !targets.insert((skill.definition.placement as u8, target.clone())) {
            return Err(ServerError::Invalid);
        }
        let size = usize::try_from(meta.size_bytes).map_err(|_| ServerError::Invalid)?;
        *total_bytes = total_bytes.checked_add(size).ok_or(ServerError::Invalid)?;
        *total_count += 1;
        if skill.definition.source.is_remote() {
            let descriptor = RemoteAssetDescriptor {
                kind: skill.definition.kind,
                placement: skill.definition.placement,
                target,
                sha256: meta.sha256.clone(),
                size_bytes: meta.size_bytes,
                source_id: skill.definition.id.clone(),
                revision: revision.clone(),
                locator: locator.clone(),
                is_approved: skill.definition.is_approved,
                credential: None,
            };
            descriptor
                .ensure_valid()
                .map_err(|_| ServerError::Invalid)?;
            resolved.remote_assets.push(descriptor);
        } else {
            let bytes = blobs::load_skill_blob(&server.store, skill, locator, &meta.sha256)
                .await?
                .ok_or(ServerError::Unavailable)?;
            let mut asset = ResolvedAsset::new(
                skill.definition.kind,
                skill.definition.placement,
                target,
                bytes,
            );
            if skill.definition.is_approved {
                asset = asset.approved();
            }
            asset.ensure_valid().map_err(|_| ServerError::Invalid)?;
            resolved.inline_assets.push(asset);
        }
    }
    if skill.definition.source.is_remote()
        && let Some(cred_id) = &skill.definition.credential_id
        && seen_creds.insert((cred_id.clone(), skill.definition.id.clone()))
    {
        resolved
            .credential_requests
            .push(gatehouse_vault::LeaseRequest {
                credential_id: cred_id.clone(),
                session_id,
                environment_name: ASSET_AUTH_ENV.into(),
                purpose: CredentialPurpose::AssetFetch,
                recipient: skill.definition.id.clone(),
                ttl_seconds: 300,
            });
    }
    Ok(())
}
