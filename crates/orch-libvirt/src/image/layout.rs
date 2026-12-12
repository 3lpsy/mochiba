use std::path::Path;

use orch_runtime::RuntimeError;
use serde::Deserialize;

use super::extract::{ExtractionBudget, extract_layer_archive};
use super::safety::{is_gzip_magic, parse_sha256_digest, read_bounded_file, read_verified_blob};

const MAX_MANIFEST_BYTES: usize = 4 * 1024 * 1024;

#[derive(Deserialize)]
struct OciIndex {
    manifests: Vec<OciDescriptor>,
}

#[derive(Deserialize)]
struct OciDocument {
    #[serde(default)]
    manifests: Vec<OciDescriptor>,
    #[serde(default)]
    layers: Vec<OciDescriptor>,
}

#[derive(Deserialize)]
struct OciDescriptor {
    digest: String,
    #[serde(rename = "mediaType", default)]
    media_type: String,
    #[serde(default)]
    platform: Option<OciPlatform>,
}

#[derive(Deserialize)]
struct OciPlatform {
    #[serde(default)]
    os: String,
    #[serde(default)]
    architecture: String,
}

/// Unpack a verified OCI image layout, resolving multi-arch indexes and checking the pinned digest.
pub(crate) fn unpack_oci_layout(
    bundle_dir: &Path,
    expected_digest_hex: &str,
    rootfs_dir: &Path,
    budget: &mut ExtractionBudget,
) -> Result<(), RuntimeError> {
    let index_path = bundle_dir.join("index.json");
    if !index_path.is_file() {
        return Err(RuntimeError::Backend(
            "staged OCI bundle is missing index.json".to_owned(),
        ));
    }
    let index_bytes = read_bounded_file(&index_path, MAX_MANIFEST_BYTES)?;
    let index: OciIndex = serde_json::from_slice(&index_bytes)
        .map_err(|_| RuntimeError::Backend("invalid OCI index.json".to_owned()))?;
    let expected_full = format!("sha256:{expected_digest_hex}");
    let root_desc = index
        .manifests
        .iter()
        .find(|desc| desc.digest == expected_full)
        .ok_or_else(|| {
            RuntimeError::Backend(
                "OCI layout index.json does not contain the pinned image digest".to_owned(),
            )
        })?;
    let root_hex = parse_sha256_digest(&root_desc.digest)?;
    let root_blob = bundle_dir.join("blobs/sha256").join(root_hex);
    let root_bytes = read_verified_blob(&root_blob, root_hex, MAX_MANIFEST_BYTES)?;
    let doc: OciDocument = serde_json::from_slice(&root_bytes)
        .map_err(|_| RuntimeError::Backend("invalid OCI image manifest or index".to_owned()))?;

    let layers = if !doc.layers.is_empty() {
        doc.layers
    } else if !doc.manifests.is_empty() {
        resolve_platform_manifest_layers(bundle_dir, &doc.manifests)?
    } else {
        return Err(RuntimeError::Backend(
            "OCI image manifest contains no rootfs layers".to_owned(),
        ));
    };

    for layer in &layers {
        let hex = parse_sha256_digest(&layer.digest)?;
        let layer_path = bundle_dir.join("blobs/sha256").join(hex);
        let is_gzip = layer.media_type.contains("gzip") || is_gzip_magic(&layer_path)?;
        extract_layer_archive(&layer_path, Some(hex), is_gzip, rootfs_dir, budget)?;
    }
    Ok(())
}

fn resolve_platform_manifest_layers(
    bundle_dir: &Path,
    manifests: &[OciDescriptor],
) -> Result<Vec<OciDescriptor>, RuntimeError> {
    let target_arch = oci_target_arch()?;
    let selected = manifests
        .iter()
        .find(|desc| {
            desc.platform
                .as_ref()
                .is_some_and(|p| p.os == "linux" && p.architecture == target_arch)
        })
        .ok_or_else(|| {
            RuntimeError::Backend(format!(
                "OCI image index has no linux/{target_arch} manifest"
            ))
        })?;
    let manifest_hex = parse_sha256_digest(&selected.digest)?;
    let manifest_blob = bundle_dir.join("blobs/sha256").join(manifest_hex);
    let manifest_bytes = read_verified_blob(&manifest_blob, manifest_hex, MAX_MANIFEST_BYTES)?;
    let manifest: OciDocument = serde_json::from_slice(&manifest_bytes)
        .map_err(|_| RuntimeError::Backend("invalid OCI platform manifest".to_owned()))?;
    if manifest.layers.is_empty() {
        return Err(RuntimeError::Backend(
            "selected OCI platform manifest contains no rootfs layers".to_owned(),
        ));
    }
    Ok(manifest.layers)
}

fn oci_target_arch() -> Result<&'static str, RuntimeError> {
    match std::env::consts::ARCH {
        "x86_64" => Ok("amd64"),
        "aarch64" => Ok("arm64"),
        "arm" => Ok("arm"),
        "riscv64" => Ok("riscv64"),
        "powerpc64" => Ok("ppc64le"),
        "s390x" => Ok("s390x"),
        _ => Err(RuntimeError::Unsupported("host CPU architecture for OCI")),
    }
}
