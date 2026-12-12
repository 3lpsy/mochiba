use deployer::DeployError;
use mochiba_private_files::{FileKind, ensure_private};
use reqwest::{Certificate, header::HeaderValue};
use std::path::Path;
use tokio::io::AsyncReadExt;
use zeroize::Zeroizing;

const MAX_FILE_BYTES: usize = 65_536;

/// Reads a private owner-only bearer token file into a sensitive `Authorization` header.
pub(super) async fn load_auth_header(token_file: &Path) -> Result<HeaderValue, DeployError> {
    let file = open_private_token_file(token_file).await?;
    let metadata = file
        .metadata()
        .await
        .map_err(|_| DeployError::Unavailable)?;
    ensure_private(token_file, &metadata, FileKind::File).map_err(|_| DeployError::Invalid)?;

    let mut raw = Zeroizing::new(Vec::new());
    file.take((MAX_FILE_BYTES + 1) as u64)
        .read_to_end(&mut raw)
        .await
        .map_err(|_| DeployError::Unavailable)?;
    if raw.is_empty() || raw.len() > MAX_FILE_BYTES {
        return Err(DeployError::Invalid);
    }
    let text = std::str::from_utf8(&raw).map_err(|_| DeployError::Invalid)?;
    let trimmed = text.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(DeployError::Invalid);
    }
    let bearer = Zeroizing::new(format!("Bearer {trimmed}"));
    let mut header_value =
        HeaderValue::from_str(bearer.as_str()).map_err(|_| DeployError::Invalid)?;
    header_value.set_sensitive(true);
    Ok(header_value)
}

/// Reads and parses a bounded PEM CA bundle, rejecting non-regular files and empty/malformed PEM.
pub(super) async fn load_ca_bundle(ca_path: &Path) -> Result<Vec<Certificate>, DeployError> {
    let file = open_nonblocking_file(ca_path).await?;
    let metadata = file.metadata().await.map_err(|_| DeployError::Invalid)?;
    if !metadata.is_file() {
        return Err(DeployError::Invalid);
    }
    let mut pem = Vec::new();
    file.take((MAX_FILE_BYTES + 1) as u64)
        .read_to_end(&mut pem)
        .await
        .map_err(|_| DeployError::Invalid)?;
    if pem.is_empty() || pem.len() > MAX_FILE_BYTES {
        return Err(DeployError::Invalid);
    }
    let roots = Certificate::from_pem_bundle(&pem).map_err(|_| DeployError::Invalid)?;
    if roots.is_empty() {
        return Err(DeployError::Invalid);
    }
    Ok(roots)
}

async fn open_private_token_file(path: &Path) -> Result<tokio::fs::File, DeployError> {
    let mut options = tokio::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    options.open(path).await.map_err(|err| {
        #[cfg(unix)]
        if err.raw_os_error() == Some(libc::ELOOP) {
            return DeployError::Invalid;
        }
        let _ = err;
        DeployError::Unavailable
    })
}

async fn open_nonblocking_file(path: &Path) -> Result<tokio::fs::File, DeployError> {
    let mut options = tokio::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_NONBLOCK);
    options.open(path).await.map_err(|_| DeployError::Invalid)
}
