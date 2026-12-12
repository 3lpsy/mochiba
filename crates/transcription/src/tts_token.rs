use crate::SpeechError;
use reqwest::header::HeaderValue;
use std::{io::Read, path::Path};
use tokio::io::AsyncReadExt;

const MAX_TOKEN_FILE_BYTES: usize = 4096;

/// Startup check: verifies the token path is absolute and currently holds a valid bearer token.
pub(crate) fn validate_token_file_sync(path: &Path) -> Result<(), SpeechError> {
    if !path.is_absolute() {
        return Err(SpeechError::Configuration);
    }
    let mut data = String::new();
    std::fs::File::open(path)
        .map_err(|_| SpeechError::Configuration)?
        .take((MAX_TOKEN_FILE_BYTES + 1) as u64)
        .read_to_string(&mut data)
        .map_err(|_| SpeechError::Configuration)?;
    let _ = parse_bearer_header(&data).map_err(|()| SpeechError::Configuration)?;
    Ok(())
}

/// Per-request non-blocking read so rotated bearer tokens take effect without a restart.
pub(crate) async fn read_bearer_header_async(path: &Path) -> Result<HeaderValue, SpeechError> {
    let file = tokio::fs::File::open(path)
        .await
        .map_err(|_| SpeechError::Service)?;
    let mut data = String::new();
    file.take((MAX_TOKEN_FILE_BYTES + 1) as u64)
        .read_to_string(&mut data)
        .await
        .map_err(|_| SpeechError::Service)?;
    parse_bearer_header(&data).map_err(|()| SpeechError::Service)
}

fn parse_bearer_header(raw: &str) -> Result<HeaderValue, ()> {
    if raw.len() > MAX_TOKEN_FILE_BYTES {
        return Err(());
    }
    let token = raw.trim_end_matches(['\r', '\n']);
    if token.is_empty() || !token.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(());
    }
    let mut value = HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| ())?;
    value.set_sensitive(true);
    Ok(value)
}
