use std::io::Read;
use std::path::{Path, PathBuf};

use deployer::DeployError;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::safety::open_regular_nofollow;

const MAX_JSON_BYTES: u64 = 4 * 1024 * 1024;
const MAX_LAYERS: usize = 256;

/// Verified metadata and on-disk path for a single OCI image layer blob.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerBlob {
    pub digest_hex: String,
    pub expected_size: Option<u64>,
    pub blob_path: PathBuf,
    pub media_type: String,
}

#[derive(Deserialize)]
struct OciIndex {
    manifests: Vec<Descriptor>,
}

#[derive(Deserialize)]
struct ManifestOrIndex {
    #[serde(default)]
    manifests: Option<Vec<Descriptor>>,
    #[serde(default)]
    layers: Option<Vec<Descriptor>>,
}

#[derive(Deserialize)]
struct OciManifest {
    layers: Vec<Descriptor>,
}

#[derive(Deserialize)]
struct Descriptor {
    #[serde(rename = "mediaType", default)]
    media_type: String,
    digest: String,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    platform: Option<Platform>,
}

#[derive(Deserialize)]
struct Platform {
    #[serde(default)]
    os: String,
    #[serde(default)]
    architecture: String,
    #[serde(default)]
    variant: Option<String>,
}

/// Resolve and digest-verify an OCI layout directory for the host Linux architecture.
pub fn resolve_layers(layout_dir: &Path, image_ref: &str) -> Result<Vec<LayerBlob>, DeployError> {
    resolve_layers_for_arch(layout_dir, image_ref, host_oci_arch())
}

/// Resolve and digest-verify an OCI layout directory for `linux/<target_arch>`.
pub fn resolve_layers_for_arch(
    layout_dir: &Path,
    image_ref: &str,
    target_arch: &str,
) -> Result<Vec<LayerBlob>, DeployError> {
    let expected_hex = orch_image_ref::sha256_hex(image_ref).map_err(|_| DeployError::Invalid)?;
    let expected_digest = format!("sha256:{expected_hex}");

    let index_bytes = read_bounded_regular(&layout_dir.join("index.json"), MAX_JSON_BYTES)?;
    let index: OciIndex = serde_json::from_slice(&index_bytes).map_err(|_| DeployError::Invalid)?;
    let top_descriptor = index
        .manifests
        .into_iter()
        .find(|entry| entry.digest == expected_digest)
        .ok_or(DeployError::Invalid)?;

    let top_bytes = read_verified_json_blob(layout_dir, expected_hex, top_descriptor.size)?;
    let parsed: ManifestOrIndex =
        serde_json::from_slice(&top_bytes).map_err(|_| DeployError::Invalid)?;

    let layers = if let Some(manifests) = parsed.manifests {
        let selected = select_linux_manifest(manifests, target_arch)?;
        let selected_hex = parse_sha256_digest(&selected.digest)?;
        let manifest_bytes = read_verified_json_blob(layout_dir, selected_hex, selected.size)?;
        let manifest: OciManifest =
            serde_json::from_slice(&manifest_bytes).map_err(|_| DeployError::Invalid)?;
        manifest.layers
    } else if let Some(layers) = parsed.layers {
        layers
    } else {
        return Err(DeployError::Invalid);
    };

    if layers.is_empty() || layers.len() > MAX_LAYERS {
        return Err(DeployError::Invalid);
    }

    let blobs_root = layout_dir.join("blobs").join("sha256");
    let mut resolved = Vec::with_capacity(layers.len());
    for layer in layers {
        let hex = parse_sha256_digest(&layer.digest)?;
        resolved.push(LayerBlob {
            digest_hex: hex.to_owned(),
            expected_size: layer.size,
            blob_path: blobs_root.join(hex),
            media_type: layer.media_type,
        });
    }
    Ok(resolved)
}

fn select_linux_manifest(
    manifests: Vec<Descriptor>,
    target_arch: &str,
) -> Result<Descriptor, DeployError> {
    manifests
        .into_iter()
        .find(|entry| {
            let Some(platform) = entry.platform.as_ref() else {
                return false;
            };
            let variant_ok = target_arch != "arm64"
                || platform
                    .variant
                    .as_deref()
                    .is_none_or(|variant| variant.is_empty() || variant == "v8");
            platform.os == "linux" && platform.architecture == target_arch && variant_ok
        })
        .ok_or(DeployError::Invalid)
}

fn read_verified_json_blob(
    layout_dir: &Path,
    expected_hex: &str,
    expected_size: Option<u64>,
) -> Result<Vec<u8>, DeployError> {
    let blob_path = layout_dir.join("blobs").join("sha256").join(expected_hex);
    let bytes = read_bounded_regular(&blob_path, MAX_JSON_BYTES)?;
    if expected_size.is_some_and(|expected| expected != bytes.len() as u64) {
        return Err(DeployError::Invalid);
    }
    let actual = hex::encode(Sha256::digest(&bytes));
    if actual != expected_hex {
        return Err(DeployError::Invalid);
    }
    Ok(bytes)
}

fn read_bounded_regular(path: &Path, max_bytes: u64) -> Result<Vec<u8>, DeployError> {
    let mut file = open_regular_nofollow(path)?;
    let len = file.metadata().map_err(|_| DeployError::Unavailable)?.len();
    if len == 0 || len > max_bytes {
        return Err(DeployError::Invalid);
    }
    let mut bytes = Vec::with_capacity(usize::try_from(len).unwrap_or(0));
    file.by_ref()
        .take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| DeployError::Unavailable)?;
    if bytes.is_empty() || bytes.len() as u64 > max_bytes {
        return Err(DeployError::Invalid);
    }
    Ok(bytes)
}

fn parse_sha256_digest(digest: &str) -> Result<&str, DeployError> {
    let hex = digest.strip_prefix("sha256:").ok_or(DeployError::Invalid)?;
    if hex.len() == 64
        && hex
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        Ok(hex)
    } else {
        Err(DeployError::Invalid)
    }
}

fn host_oci_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => other,
    }
}
