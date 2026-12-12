use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};

use gatehouse_wire::{AssetRefreshPolicy, CachedSkill, HarnessKind, MAX_ASSET_COLLECTION_BYTES};
use mochiba_state::{Gatehouse, Principal, Profile, ServerError};
use tokio::{sync::Semaphore, task::JoinSet};

use crate::{
    blobs,
    catalog::{
        build_cached_skill, compute_bundle_sha256, effective_file_digests, file_digests_from_bytes,
        record_fetch_failure, resolve_target,
    },
    fetch::{FetchFailure, fetch_source},
    validation::ensure_definition,
};

const ON_ATTACH_CONCURRENCY: usize = 4;
const ON_ATTACH_TOTAL_BUDGET: Duration = Duration::from_secs(30);
pub(crate) const MAX_PROFILE_ASSETS: usize = 1000;
pub(crate) const MAX_REMOTE_ASSETS: usize = 512;

/// Strictly offline catalog validation called by `SessionPolicy::put_profile` under lock.
pub(crate) async fn ensure_profile_skills_offline(
    server: &Gatehouse,
    profile: &Profile,
) -> Result<(), ServerError> {
    if profile.skill_ids.len() > 128 {
        return Err(ServerError::Invalid);
    }
    let mut targets = BTreeSet::new();
    let mut total_count = profile.assets.len();
    let mut remote_count = 0_usize;
    let mut total_bytes = 0_usize;
    for asset in &profile.assets {
        if !targets.insert((asset.placement as u8, asset.target.clone())) {
            return Err(ServerError::Invalid);
        }
        total_bytes = total_bytes
            .checked_add(asset.content.len())
            .ok_or(ServerError::Invalid)?;
    }
    for id in &profile.skill_ids {
        mochiba_state::service::ensure_name(id)?;
        let (_, skill): (_, CachedSkill) = server.document("skills", id).await?;
        if !skill.definition.enabled {
            continue;
        }
        ensure_definition(&skill.definition, &server.remote_assets)?;
        let digests = effective_file_digests(&skill)?;
        if digests.is_empty() {
            return Err(ServerError::Invalid);
        }
        for (locator, meta) in &digests {
            let target = resolve_target(&skill.definition, locator);
            if !targets.insert((skill.definition.placement as u8, target)) {
                return Err(ServerError::Invalid);
            }
            let size = usize::try_from(meta.size_bytes).map_err(|_| ServerError::Invalid)?;
            total_bytes = total_bytes.checked_add(size).ok_or(ServerError::Invalid)?;
            total_count += 1;
            if skill.definition.source.is_remote() {
                remote_count += 1;
            }
        }
    }
    if total_count > MAX_PROFILE_ASSETS
        || remote_count > MAX_REMOTE_ASSETS
        || total_bytes > MAX_ASSET_COLLECTION_BYTES
    {
        return Err(ServerError::Invalid);
    }
    Ok(())
}

/// Fetch all enabled `OnAttach` remote assets for `profile` outside the mutation lock.
pub(crate) async fn fetch_on_attach_assets(
    server: &Gatehouse,
    actor: &Principal,
    profile: &Profile,
    harness: HarnessKind,
) -> Result<BTreeMap<String, CachedSkill>, ServerError> {
    let mut targets = Vec::new();
    for id in &profile.skill_ids {
        let (doc, skill): (_, CachedSkill) = server.document("skills", id).await?;
        if skill.definition.enabled
            && skill.definition.source.is_remote()
            && skill.definition.refresh_policy == AssetRefreshPolicy::OnAttach
        {
            ensure_definition(&skill.definition, &server.remote_assets)?;
            targets.push((id.clone(), doc.revision, skill));
        }
    }
    if targets.is_empty() {
        return Ok(BTreeMap::new());
    }
    let semaphore = Arc::new(Semaphore::new(ON_ATTACH_CONCURRENCY));
    let mut tasks = JoinSet::new();
    for (id, revision, skill) in targets {
        let server = server.clone();
        let actor = actor.clone();
        let profile_id = profile.id;
        let semaphore = Arc::clone(&semaphore);
        tasks.spawn(async move {
            let _permit = semaphore
                .acquire_owned()
                .await
                .map_err(|_| ServerError::Unavailable)?;
            fetch_single_on_attach(&server, &actor, profile_id, harness, &id, revision, skill)
                .await
                .map(|updated| (id, updated))
        });
    }
    tokio::time::timeout(ON_ATTACH_TOTAL_BUDGET, async {
        let mut results = BTreeMap::new();
        while let Some(joined) = tasks.join_next().await {
            let (id, updated) = joined.map_err(|_| ServerError::AssetRefreshFailed)??;
            results.insert(id, updated);
        }
        Ok::<_, ServerError>(results)
    })
    .await
    .map_err(|_| ServerError::AssetRefreshFailed)?
}

async fn fetch_single_on_attach(
    server: &Gatehouse,
    actor: &Principal,
    profile_id: gatehouse_wire::ProfileId,
    harness: HarnessKind,
    id: &str,
    revision: u64,
    skill: CachedSkill,
) -> Result<CachedSkill, ServerError> {
    let bearer = if let Some(cred_id) = &skill.definition.credential_id {
        let token = server
            .vault()?
            .resolve_asset_for_session(
                gatehouse_vault::Access {
                    actor_id: actor.actor_id,
                    is_admin: actor.is_admin,
                },
                cred_id,
                id,
                profile_id,
                harness,
            )
            .await?;
        Some(token)
    } else {
        None
    };
    let fetched = match fetch_source(
        &server.remote_assets,
        &skill.definition,
        bearer.as_ref(),
        server.remote_assets.on_attach_timeout,
    )
    .await
    {
        Ok(fetched) => fetched,
        Err(failure) => {
            record_fetch_failure(server, id, revision, skill, failure).await;
            return Err(failure.status);
        }
    };
    let preview_digests = file_digests_from_bytes(&fetched.files)?;
    let sha256 = compute_bundle_sha256(&preview_digests);
    if let Some(expected) = &skill.definition.expected_sha256
        && !sha256.eq_ignore_ascii_case(expected)
    {
        record_fetch_failure(
            server,
            id,
            revision,
            skill,
            FetchFailure::new(
                ServerError::Invalid,
                "digest_mismatch",
                "Fetched asset digest did not match expected_sha256",
            ),
        )
        .await;
        return Err(ServerError::Invalid);
    }
    let file_digests = blobs::store_blobs(&server.store, &fetched.files).await?;
    let updated = build_cached_skill(skill.definition, &fetched, file_digests, sha256);
    let _ = server.save("skills", id, Some(revision), &updated).await;
    Ok(updated)
}
