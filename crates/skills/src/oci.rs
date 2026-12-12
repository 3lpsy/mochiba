use std::{collections::BTreeMap, time::Duration};

use gatehouse_wire::{MAX_ASSET_COLLECTION_BYTES, SkillDefinition, SkillSource};
use mochiba_state::{RemoteAssetFetchPolicy, ServerError, service::digest};
use orch_runtime::SecretString;
use serde::Deserialize;
use url::Url;

use crate::{
    fetch::{FetchFailure, FetchedAsset},
    oci_auth::fetch_with_registry_auth,
    oci_layer::{ensure_oci_result, fetch_and_extract_layer},
    source_url::parse_oci_reference,
    validation::single_file_locator,
};

const MAX_MANIFEST_BYTES: usize = 256 * 1024;
const MAX_OCI_LAYERS: usize = 8;
const MAX_EXTRACTED_FILES: usize = 128;
const MANIFEST_ACCEPT: &str = "application/vnd.oci.image.manifest.v1+json, application/vnd.docker.distribution.manifest.v2+json";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OciManifest {
    #[serde(default)]
    media_type: Option<String>,
    #[serde(default)]
    manifests: Option<Vec<serde_json::Value>>,
    #[serde(default)]
    layers: Vec<OciDescriptor>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OciDescriptor {
    pub media_type: String,
    pub digest: String,
    #[serde(default)]
    pub size: u64,
}

pub(crate) async fn fetch_oci(
    policy: &RemoteAssetFetchPolicy,
    definition: &SkillDefinition,
    bearer_token: Option<&SecretString>,
    timeout: Duration,
) -> Result<FetchedAsset, FetchFailure> {
    let SkillSource::Oci { reference, path } = &definition.source else {
        return Err(FetchFailure::new(
            ServerError::Invalid,
            "invalid_source",
            "Expected OCI source",
        ));
    };
    let oci = parse_oci_reference(reference, policy).map_err(|_| {
        FetchFailure::new(
            ServerError::Invalid,
            "invalid_oci_reference",
            "OCI reference must be digest-pinned with an explicit registry host",
        )
    })?;
    let manifest_url = Url::parse(&format!(
        "{}://{}/v2/{}/manifests/{}",
        oci.scheme,
        oci.authority(),
        oci.repository,
        oci.digest
    ))
    .map_err(|_| {
        FetchFailure::new(
            ServerError::Invalid,
            "invalid_oci_reference",
            "Invalid OCI manifest URL",
        )
    })?;
    let (manifest_bytes, active_token) = fetch_with_registry_auth(
        policy,
        &manifest_url,
        Some(MANIFEST_ACCEPT),
        bearer_token,
        MAX_MANIFEST_BYTES,
        timeout,
    )
    .await?;
    if format!("sha256:{}", digest(&manifest_bytes)) != oci.digest {
        return Err(FetchFailure::new(
            ServerError::Invalid,
            "digest_mismatch",
            "OCI manifest digest does not match pinned reference",
        ));
    }
    let manifest = parse_and_validate_manifest(&manifest_bytes, policy.max_archive_bytes)?;
    let single_file_key = single_file_locator(definition).map_err(|_| {
        FetchFailure::new(
            ServerError::Invalid,
            "invalid_target",
            "Invalid target path",
        )
    })?;
    let token_ref = active_token.as_ref().or(bearer_token);
    let mut remaining_budget = policy.max_archive_bytes;
    let mut files = BTreeMap::new();
    let mut total_extracted = 0_usize;
    let is_single_layer = manifest.layers.len() == 1;

    for layer in &manifest.layers {
        let extracted = fetch_and_extract_layer(
            policy,
            &oci,
            layer,
            token_ref,
            path,
            &single_file_key,
            is_single_layer,
            &mut remaining_budget,
            timeout,
        )
        .await?;
        for (name, content) in extracted {
            total_extracted = total_extracted.checked_add(content.len()).ok_or_else(|| {
                FetchFailure::new(
                    ServerError::Invalid,
                    "size_limit",
                    "Extracted OCI files exceed collection limit",
                )
            })?;
            if files.len() >= MAX_EXTRACTED_FILES
                || total_extracted > MAX_ASSET_COLLECTION_BYTES
                || files.insert(name, content).is_some()
            {
                return Err(FetchFailure::new(
                    ServerError::Invalid,
                    "invalid_archive",
                    "OCI layers contain duplicate files or exceed limits",
                ));
            }
        }
    }
    ensure_oci_result(definition.kind, &files)?;
    Ok(FetchedAsset {
        files,
        resolved_revision: Some(oci.digest),
    })
}

fn parse_and_validate_manifest(
    bytes: &[u8],
    max_archive_bytes: usize,
) -> Result<OciManifest, FetchFailure> {
    let manifest: OciManifest = serde_json::from_slice(bytes).map_err(|_| {
        FetchFailure::new(
            ServerError::Invalid,
            "invalid_manifest",
            "OCI manifest JSON is invalid",
        )
    })?;
    if manifest.manifests.is_some()
        || manifest
            .media_type
            .as_deref()
            .is_some_and(|media| media.contains("manifest.list") || media.contains("image.index"))
        || manifest.layers.is_empty()
        || manifest.layers.len() > MAX_OCI_LAYERS
    {
        return Err(FetchFailure::new(
            ServerError::Invalid,
            "invalid_manifest",
            "OCI manifest must be a single image/artifact manifest with 1 to 8 layers",
        ));
    }
    let declared_total: u64 = manifest
        .layers
        .iter()
        .try_fold(0_u64, |acc, layer| acc.checked_add(layer.size))
        .ok_or_else(|| {
            FetchFailure::new(
                ServerError::Invalid,
                "size_limit",
                "OCI layer sizes overflow limit",
            )
        })?;
    if declared_total > max_archive_bytes as u64 {
        return Err(FetchFailure::new(
            ServerError::Invalid,
            "size_limit",
            "OCI artifact layers exceed archive size limit",
        ));
    }
    Ok(manifest)
}
