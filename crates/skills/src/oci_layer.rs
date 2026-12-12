use std::{collections::BTreeMap, time::Duration};

use gatehouse_wire::{AssetKind, MAX_ASSET_BYTES};
use mochiba_state::{RemoteAssetFetchPolicy, ServerError, service::digest};
use orch_runtime::SecretString;
use url::Url;

use crate::{
    blobs::is_sha256_hex,
    fetch::FetchFailure,
    oci::OciDescriptor,
    oci_auth::fetch_with_registry_auth,
    source_url::OciReference,
    tar_extract::{ExtractOptions, extract_gzip, extract_tar},
    validation::ensure_skill_content,
};

#[allow(clippy::too_many_arguments)]
pub(crate) async fn fetch_and_extract_layer(
    policy: &RemoteAssetFetchPolicy,
    oci: &OciReference,
    layer: &OciDescriptor,
    token_ref: Option<&SecretString>,
    path: &str,
    single_file_key: &str,
    is_single_layer: bool,
    remaining_budget: &mut usize,
    timeout: Duration,
) -> Result<BTreeMap<String, Vec<u8>>, FetchFailure> {
    let hex_digest = layer
        .digest
        .strip_prefix("sha256:")
        .filter(|hex| is_sha256_hex(hex))
        .ok_or_else(|| {
            FetchFailure::new(
                ServerError::Invalid,
                "invalid_manifest",
                "OCI layer digest is malformed",
            )
        })?;
    let blob_url = Url::parse(&format!(
        "{}://{}/v2/{}/blobs/{}",
        oci.scheme,
        oci.authority(),
        oci.repository,
        layer.digest
    ))
    .map_err(|_| {
        FetchFailure::new(
            ServerError::Invalid,
            "invalid_manifest",
            "Invalid OCI blob URL",
        )
    })?;
    let (blob_bytes, _) = fetch_with_registry_auth(
        policy,
        &blob_url,
        None,
        token_ref,
        *remaining_budget,
        timeout,
    )
    .await?;
    *remaining_budget = remaining_budget.saturating_sub(blob_bytes.len());
    if !digest(&blob_bytes).eq_ignore_ascii_case(hex_digest) {
        return Err(FetchFailure::new(
            ServerError::Invalid,
            "digest_mismatch",
            "OCI layer digest does not match manifest",
        ));
    }
    extract_layer(
        &layer.media_type,
        blob_bytes,
        path,
        single_file_key,
        is_single_layer,
    )
    .await
}

pub(crate) async fn extract_layer(
    media_type: &str,
    blob: Vec<u8>,
    selected: &str,
    single_file_key: &str,
    is_single_layer: bool,
) -> Result<BTreeMap<String, Vec<u8>>, FetchFailure> {
    let base_media = media_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let options = ExtractOptions {
        strip_top_dir: false,
        require_skill_md: false,
        single_file_key: single_file_key.to_owned(),
    };
    let selected = selected.trim_matches('/').to_owned();
    if is_gzip_tar_media(&base_media) {
        return tokio::task::spawn_blocking(gatehouse_trace_context::in_current_context_blocking(
            move || extract_gzip(&blob, &selected, &options),
        ))
        .await
        .map_err(|_| {
            FetchFailure::new(
                ServerError::AssetRefreshFailed,
                "extract_failed",
                "OCI layer extraction failed",
            )
        })?;
    }
    if is_plain_tar_media(&base_media) {
        return tokio::task::spawn_blocking(gatehouse_trace_context::in_current_context_blocking(
            move || extract_tar(&blob, &selected, &options),
        ))
        .await
        .map_err(|_| {
            FetchFailure::new(
                ServerError::AssetRefreshFailed,
                "extract_failed",
                "OCI layer extraction failed",
            )
        })?;
    }
    if is_single_layer
        && selected.is_empty()
        && is_allowed_raw_media(&base_media)
        && blob.len() <= MAX_ASSET_BYTES
    {
        return Ok([(single_file_key.to_owned(), blob)].into());
    }
    Err(FetchFailure::new(
        ServerError::Invalid,
        "unsupported_media_type",
        "Unsupported OCI layer media type",
    ))
}

pub(crate) fn ensure_oci_result(
    kind: AssetKind,
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<(), FetchFailure> {
    if files.is_empty() {
        return Err(FetchFailure::new(
            ServerError::Invalid,
            "invalid_archive",
            "OCI artifact yielded no matching files",
        ));
    }
    if kind == AssetKind::Skill {
        let skill_md = files.get("SKILL.md").ok_or_else(|| {
            FetchFailure::new(
                ServerError::Invalid,
                "invalid_content",
                "OCI skill artifact is missing SKILL.md",
            )
        })?;
        let text = std::str::from_utf8(skill_md).map_err(|_| {
            FetchFailure::new(
                ServerError::Invalid,
                "invalid_content",
                "OCI SKILL.md must be valid UTF-8",
            )
        })?;
        ensure_skill_content(text).map_err(|_| {
            FetchFailure::new(
                ServerError::Invalid,
                "invalid_content",
                "OCI SKILL.md is empty or invalid",
            )
        })?;
    }
    Ok(())
}

fn is_gzip_tar_media(media: &str) -> bool {
    media.ends_with("tar+gzip") || media.ends_with("tar.gzip") || media == "application/gzip"
}

fn is_plain_tar_media(media: &str) -> bool {
    media.ends_with("+tar")
        || media == "application/x-tar"
        || media
            .strip_suffix(".tar")
            .is_some_and(|prefix| !prefix.is_empty())
}

fn is_allowed_raw_media(media: &str) -> bool {
    media.starts_with("text/")
        || matches!(
            media,
            "application/json"
                | "application/yaml"
                | "application/x-yaml"
                | "application/toml"
                | "application/javascript"
                | "application/octet-stream"
        )
}
