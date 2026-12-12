use gatehouse_wire::{
    AssetKind, AssetPlacement, CredentialLease, CredentialPurpose, EnsureValid, MAX_ASSET_BYTES,
    MAX_ASSET_COLLECTION_BYTES, ResolvedAsset,
};
use orch_runtime::SecretString;
use orch_secrets::{CredentialBroker, SessionCredentialScope};
use thiserror::Error;

use crate::{AssetMaterializer, MaterializedAssets};

/// A resolved source revision and digest prevent mutable sources changing approved assets.
#[derive(Debug, Clone)]
pub struct RemoteAsset {
    pub kind: AssetKind,
    pub placement: AssetPlacement,
    pub target: String,
    pub sha256: String,
    pub source_id: String,
    pub revision: String,
    pub locator: String,
    pub is_approved: bool,
    pub credential: Option<CredentialLease>,
}

/// Source adapters enforce their configured hosts and return at most `max_bytes` bytes.
pub trait AssetSource: Send + Sync {
    fn fetch(
        &self,
        asset: &RemoteAsset,
        credential: Option<&SecretString>,
        max_bytes: usize,
    ) -> Result<Vec<u8>, AssetFetchError>;
}

#[derive(Debug, Error)]
pub enum AssetFetchError {
    #[error("remote asset manifest is invalid")]
    Invalid,
    #[error("asset credential authorization denied")]
    Denied,
    #[error("remote asset source unavailable")]
    Unavailable,
    #[error("asset installation failed")]
    Installation,
}

/// Resolve, redeem credentials (deduplicated per unique lease), and SHA-256 verify remote assets.
pub fn fetch_and_verify(
    source: &dyn AssetSource,
    broker: &dyn CredentialBroker,
    scope: &SessionCredentialScope,
    assets: &[RemoteAsset],
    now: u64,
) -> Result<Vec<ResolvedAsset>, AssetFetchError> {
    if assets.len() > 512 {
        return Err(AssetFetchError::Invalid);
    }
    let mut resolved = Vec::with_capacity(assets.len());
    let mut redeemed: Vec<(&CredentialLease, SecretString)> = Vec::new();
    let mut total: usize = 0;
    for asset in assets {
        ensure_manifest(asset)?;
        let credential_idx = asset
            .credential
            .as_ref()
            .map(|lease| redeem_deduplicated(lease, asset, broker, scope, now, &mut redeemed))
            .transpose()?;
        let credential = credential_idx.map(|idx| &redeemed[idx].1);
        let content = source.fetch(asset, credential, MAX_ASSET_BYTES)?;
        total = total
            .checked_add(content.len())
            .ok_or(AssetFetchError::Invalid)?;
        if content.len() > MAX_ASSET_BYTES || total > MAX_ASSET_COLLECTION_BYTES {
            return Err(AssetFetchError::Invalid);
        }
        let value = ResolvedAsset {
            kind: asset.kind,
            placement: asset.placement,
            target: asset.target.clone(),
            sha256: asset.sha256.clone(),
            content,
            is_approved: asset.is_approved,
        };
        value.ensure_valid().map_err(|_| AssetFetchError::Invalid)?;
        resolved.push(value);
    }
    Ok(resolved)
}

/// Resolve and verify the entire remote manifest before writing any managed asset.
pub fn fetch_and_materialize(
    source: &dyn AssetSource,
    broker: &dyn CredentialBroker,
    scope: &SessionCredentialScope,
    assets: &[RemoteAsset],
    materializer: &AssetMaterializer,
    now: u64,
) -> Result<MaterializedAssets, AssetFetchError> {
    let resolved = fetch_and_verify(source, broker, scope, assets, now)?;
    // Harness placements go to the scope's harness skills directory, as session launch does.
    materializer
        .materialize_for(scope.harness, &resolved)
        .map_err(|_| AssetFetchError::Installation)
}

/// Verify remote assets and materialize them atomically alongside inline assets.
pub fn fetch_and_materialize_with_inline(
    source: &dyn AssetSource,
    broker: &dyn CredentialBroker,
    scope: &SessionCredentialScope,
    inline_assets: &[ResolvedAsset],
    remote_assets: &[RemoteAsset],
    materializer: &AssetMaterializer,
    now: u64,
) -> Result<MaterializedAssets, AssetFetchError> {
    let fetched = fetch_and_verify(source, broker, scope, remote_assets, now)?;
    let mut combined = Vec::with_capacity(inline_assets.len() + fetched.len());
    combined.extend(inline_assets.iter().cloned());
    combined.extend(fetched);
    materializer
        .materialize_for(scope.harness, &combined)
        .map_err(|_| AssetFetchError::Installation)
}

fn redeem_deduplicated<'a>(
    lease: &'a CredentialLease,
    asset: &RemoteAsset,
    broker: &dyn CredentialBroker,
    scope: &SessionCredentialScope,
    now: u64,
    redeemed: &mut Vec<(&'a CredentialLease, SecretString)>,
) -> Result<usize, AssetFetchError> {
    lease.ensure_valid().map_err(|_| AssetFetchError::Invalid)?;
    if lease.purpose != CredentialPurpose::AssetFetch || lease.recipient != asset.source_id {
        return Err(AssetFetchError::Denied);
    }
    if let Some(index) = redeemed.iter().position(|(existing, _)| *existing == lease) {
        return Ok(index);
    }
    let secret = broker
        .redeem(lease, scope, now)
        .map_err(|_| AssetFetchError::Denied)?;
    redeemed.push((lease, secret));
    Ok(redeemed.len() - 1)
}

fn ensure_manifest(asset: &RemoteAsset) -> Result<(), AssetFetchError> {
    if asset.source_id.is_empty()
        || asset.source_id.len() > 128
        || !asset
            .source_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        || asset.revision.trim().is_empty()
        || asset.revision.len() > 256
        || asset.revision.contains('\0')
        || asset.locator.trim().is_empty()
        || asset.locator.len() > 4096
        || asset.locator.contains('\0')
        || asset.sha256.len() != 64
        || !asset.sha256.bytes().all(|b| b.is_ascii_hexdigit())
        || asset.target.is_empty()
        || asset.target.len() > 4096
        || std::path::Path::new(&asset.target)
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
        || (asset.kind == AssetKind::Plugin && !asset.is_approved)
    {
        return Err(AssetFetchError::Invalid);
    }
    Ok(())
}
