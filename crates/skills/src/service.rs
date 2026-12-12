use std::{collections::BTreeMap, future::Future};

use gatehouse_wire::{
    AssetKind, CachedSkill, HarnessKind, ResolvedAsset, SessionId, SkillDefinition,
};
use mochiba_state::{Gatehouse, Principal, Profile, ServerError, Versioned};

use crate::{
    attach::{ensure_profile_skills_offline, fetch_on_attach_assets},
    blobs,
    cache_reuse::{is_cache_reusable, reuse_cached_skill},
    catalog::{
        compute_bundle_sha256, effective_file_digests, file_digests_from_bytes,
        persist_fetched_skill, record_fetch_failure, resolve_target,
    },
    fetch::{FetchFailure, fetch_source},
    resolve::{ResolvedProfileAssets, resolve_profile_assets_for_session},
    validation::ensure_definition,
};

pub trait SkillService {
    fn put_skill(
        &self,
        actor: &Principal,
        revision: Option<u64>,
        definition: SkillDefinition,
    ) -> impl Future<Output = Result<Versioned<CachedSkill>, ServerError>> + Send;
    fn refetch_skill(
        &self,
        actor: &Principal,
        id: &str,
        revision: u64,
        approve_plugin_change: bool,
    ) -> impl Future<Output = Result<Versioned<CachedSkill>, ServerError>> + Send;
    fn refresh_skill(
        &self,
        actor: &Principal,
        id: &str,
        revision: u64,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn ensure_profile_skills(
        &self,
        profile: &Profile,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn fetch_on_attach_assets(
        &self,
        actor: &Principal,
        profile: &Profile,
        harness: HarnessKind,
    ) -> impl Future<Output = Result<BTreeMap<String, CachedSkill>, ServerError>> + Send;
    fn resolve_profile_assets(
        &self,
        profile: &Profile,
        session_id: SessionId,
        prefetched: &BTreeMap<String, CachedSkill>,
    ) -> impl Future<Output = Result<ResolvedProfileAssets, ServerError>> + Send;
    fn profile_skills(
        &self,
        profile: &Profile,
    ) -> impl Future<Output = Result<Vec<ResolvedAsset>, ServerError>> + Send;
}

impl SkillService for Gatehouse {
    async fn put_skill(
        &self,
        actor: &Principal,
        revision: Option<u64>,
        definition: SkillDefinition,
    ) -> Result<Versioned<CachedSkill>, ServerError> {
        actor.ensure_admin()?;
        ensure_definition(&definition, &self.remote_assets)?;
        let current = self.store.get("skills", &definition.id).await?;
        if current.as_ref().map(|doc| doc.revision) != revision {
            return Err(ServerError::Conflict);
        }
        let previous = current
            .map(|doc| {
                serde_json::from_value::<CachedSkill>(doc.value)
                    .map_err(|_| ServerError::Unavailable)
            })
            .transpose()?;
        // Reuse retained blobs before touching Vault so admins can disable/pin during outages.
        if let Some(prev) = previous
            && is_cache_reusable(&prev, &definition)
        {
            return reuse_cached_skill(self, revision, definition, prev).await;
        }
        let bearer = resolve_catalog_bearer(self, actor, &definition).await?;
        let fetched = fetch_source(
            &self.remote_assets,
            &definition,
            bearer.as_ref(),
            self.remote_assets.request_timeout,
        )
        .await
        .map_err(|failure| failure.status)?;
        persist_fetched_skill(self, revision, definition, fetched).await
    }

    async fn refetch_skill(
        &self,
        actor: &Principal,
        id: &str,
        revision: u64,
        approve_plugin_change: bool,
    ) -> Result<Versioned<CachedSkill>, ServerError> {
        actor.ensure_admin()?;
        mochiba_state::service::ensure_name(id)?;
        let (doc, skill): (_, CachedSkill) = self.document("skills", id).await?;
        if doc.revision != revision {
            return Err(ServerError::Conflict);
        }
        ensure_definition(&skill.definition, &self.remote_assets)?;
        let bearer = resolve_catalog_bearer(self, actor, &skill.definition).await?;
        let fetched = match fetch_source(
            &self.remote_assets,
            &skill.definition,
            bearer.as_ref(),
            self.remote_assets.request_timeout,
        )
        .await
        {
            Ok(fetched) => fetched,
            Err(failure) => {
                tracing::warn!(
                    target: "gatehouse_server::skills::service",
                    skill_id = id,
                    reason = failure.code,
                    "skill refetch failed; retaining previous cache"
                );
                record_fetch_failure(self, id, revision, skill, failure).await;
                return Err(failure.status);
            }
        };
        let preview_digests = file_digests_from_bytes(&fetched.files)?;
        let new_sha256 = compute_bundle_sha256(&preview_digests);
        if let Some(expected) = &skill.definition.expected_sha256
            && !new_sha256.eq_ignore_ascii_case(expected)
        {
            record_fetch_failure(
                self,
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
        if skill.definition.kind == AssetKind::Plugin
            && !new_sha256.eq_ignore_ascii_case(&skill.sha256)
        {
            let pin_matches = skill
                .definition
                .expected_sha256
                .as_deref()
                .is_some_and(|expected| expected.eq_ignore_ascii_case(&new_sha256));
            if !pin_matches && !approve_plugin_change {
                return Err(ServerError::Conflict);
            }
        }
        persist_fetched_skill(self, Some(revision), skill.definition, fetched).await
    }

    async fn refresh_skill(
        &self,
        actor: &Principal,
        id: &str,
        revision: u64,
    ) -> Result<(), ServerError> {
        self.refetch_skill(actor, id, revision, false).await?;
        Ok(())
    }

    async fn ensure_profile_skills(&self, profile: &Profile) -> Result<(), ServerError> {
        ensure_profile_skills_offline(self, profile).await
    }

    async fn fetch_on_attach_assets(
        &self,
        actor: &Principal,
        profile: &Profile,
        harness: HarnessKind,
    ) -> Result<BTreeMap<String, CachedSkill>, ServerError> {
        fetch_on_attach_assets(self, actor, profile, harness).await
    }

    async fn resolve_profile_assets(
        &self,
        profile: &Profile,
        session_id: SessionId,
        prefetched: &BTreeMap<String, CachedSkill>,
    ) -> Result<ResolvedProfileAssets, ServerError> {
        resolve_profile_assets_for_session(self, profile, session_id, prefetched).await
    }

    async fn profile_skills(&self, profile: &Profile) -> Result<Vec<ResolvedAsset>, ServerError> {
        let mut result = Vec::new();
        for id in &profile.skill_ids {
            let (_, skill): (_, CachedSkill) = self.document("skills", id).await?;
            if !skill.definition.enabled {
                continue;
            }
            let digests = effective_file_digests(&skill)?;
            for (locator, meta) in digests {
                let bytes = blobs::load_skill_blob(&self.store, &skill, &locator, &meta.sha256)
                    .await?
                    .ok_or(ServerError::Unavailable)?;
                let mut asset = ResolvedAsset::new(
                    skill.definition.kind,
                    skill.definition.placement,
                    resolve_target(&skill.definition, &locator),
                    bytes,
                );
                if skill.definition.is_approved {
                    asset = asset.approved();
                }
                result.push(asset);
            }
        }
        Ok(result)
    }
}

async fn resolve_catalog_bearer(
    server: &Gatehouse,
    actor: &Principal,
    definition: &SkillDefinition,
) -> Result<Option<orch_runtime::SecretString>, ServerError> {
    let Some(cred_id) = &definition.credential_id else {
        return Ok(None);
    };
    let token = server
        .vault()?
        .resolve_asset_catalog(
            gatehouse_vault::Access {
                actor_id: actor.actor_id,
                is_admin: actor.is_admin,
            },
            cred_id,
            &definition.id,
        )
        .await?;
    Ok(Some(token))
}
