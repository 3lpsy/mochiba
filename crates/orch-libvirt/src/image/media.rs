use std::path::PathBuf;

use orch_runtime::RuntimeError;

pub(crate) struct PreparedMedia {
    pub disk_path: PathBuf,
    pub seed_iso_path: Option<PathBuf>,
}

/// Extract the verified 64-char lowercase hex SHA-256 digest from a digest-pinned OCI reference.
pub(crate) fn extract_pinned_sha256<'a>(
    reference: &'a str,
    field: &'static str,
) -> Result<&'a str, RuntimeError> {
    crate::config::ensure_pinned_image(reference, field)?;
    let (_, hex) = reference
        .split_once("@sha256:")
        .ok_or_else(|| RuntimeError::invalid(field, "must be pinned with an sha256 digest"))?;
    Ok(hex)
}
