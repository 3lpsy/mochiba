use std::{fmt, path::Path};

use deployer::DeployError;
use mochiba_private_files::{FileKind, ensure_private};
use serde::Deserialize;
use tokio::io::AsyncReadExt;
use zeroize::{Zeroize, Zeroizing};

const MAX_CREDENTIALS_BYTES: usize = 65_536;
const MAX_ACCESS_KEY_BYTES: usize = 128;
const MAX_SECRET_KEY_BYTES: usize = 256;
const MAX_SESSION_TOKEN_BYTES: usize = 4_096;

/// AWS `SigV4` credentials wiped on drop and redacted in debug output.
pub(crate) struct AwsCredentials {
    access_key_id: Zeroizing<String>,
    secret_access_key: Zeroizing<String>,
    session_token: Option<Zeroizing<String>>,
}

impl AwsCredentials {
    #[cfg(test)]
    pub(crate) fn from_parts(
        access_key_id: impl Into<String>,
        secret_access_key: impl Into<String>,
        session_token: Option<String>,
    ) -> Result<Self, DeployError> {
        build_credentials(
            Some(Zeroizing::new(access_key_id.into())),
            Some(Zeroizing::new(secret_access_key.into())),
            session_token.map(Zeroizing::new),
        )
    }

    pub(crate) fn access_key_id(&self) -> &str {
        self.access_key_id.as_str()
    }

    pub(crate) fn secret_access_key(&self) -> &str {
        self.secret_access_key.as_str()
    }

    pub(crate) fn session_token(&self) -> Option<&str> {
        self.session_token.as_deref().map(String::as_str)
    }
}

impl fmt::Debug for AwsCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AwsCredentials")
            .field("access_key_id", &"[redacted]")
            .field("secret_access_key", &"[redacted]")
            .field("has_session_token", &self.session_token.is_some())
            .finish()
    }
}

#[derive(Deserialize)]
struct JsonCredentials {
    #[serde(alias = "AccessKeyId")]
    access_key_id: Option<String>,
    #[serde(alias = "SecretAccessKey")]
    secret_access_key: Option<String>,
    #[serde(alias = "SessionToken")]
    session_token: Option<String>,
}

impl Drop for JsonCredentials {
    fn drop(&mut self) {
        if let Some(val) = &mut self.access_key_id {
            val.zeroize();
        }
        if let Some(val) = &mut self.secret_access_key {
            val.zeroize();
        }
        if let Some(val) = &mut self.session_token {
            val.zeroize();
        }
    }
}

/// Opens, verifies private `0600` ownership via `fstat`, and parses an AWS credentials file.
pub(crate) async fn load_credentials(path: &Path) -> Result<AwsCredentials, DeployError> {
    let mut opts = tokio::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = opts.open(path).await.map_err(|err| {
        #[cfg(unix)]
        if err.raw_os_error() == Some(libc::ELOOP) {
            return DeployError::Invalid;
        }
        DeployError::Unavailable
    })?;

    // Inspect the opened file descriptor to prevent path swap TOCTOU races.
    let meta = file
        .metadata()
        .await
        .map_err(|_| DeployError::Unavailable)?;
    ensure_private(path, &meta, FileKind::File).map_err(|_| DeployError::Invalid)?;
    if meta.len() == 0 || meta.len() > MAX_CREDENTIALS_BYTES as u64 {
        return Err(DeployError::Invalid);
    }

    let mut raw = Zeroizing::new(Vec::new());
    file.take(MAX_CREDENTIALS_BYTES as u64 + 1)
        .read_to_end(&mut raw)
        .await
        .map_err(|_| DeployError::Unavailable)?;
    if raw.is_empty() || raw.len() > MAX_CREDENTIALS_BYTES {
        return Err(DeployError::Invalid);
    }

    let owned = std::mem::take(&mut *raw);
    let text = match String::from_utf8(owned) {
        Ok(value) => Zeroizing::new(value),
        Err(err) => {
            let _wipe = Zeroizing::new(err.into_bytes());
            return Err(DeployError::Invalid);
        }
    };
    parse_credentials(&text)
}

pub(crate) fn parse_credentials(text: &str) -> Result<AwsCredentials, DeployError> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(DeployError::Invalid);
    }
    if trimmed.starts_with('{') {
        parse_json_credentials(trimmed)
    } else {
        parse_env_credentials(trimmed)
    }
}

fn parse_json_credentials(text: &str) -> Result<AwsCredentials, DeployError> {
    let mut parsed: JsonCredentials =
        serde_json::from_str(text).map_err(|_| DeployError::Invalid)?;
    build_credentials(
        parsed.access_key_id.take().map(Zeroizing::new),
        parsed.secret_access_key.take().map(Zeroizing::new),
        parsed.session_token.take().map(Zeroizing::new),
    )
}

fn parse_env_credentials(text: &str) -> Result<AwsCredentials, DeployError> {
    let mut access_key_id = None;
    let mut secret_access_key = None;
    let mut session_token = None;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let body = strip_export_prefix(line);
        let Some((raw_key, raw_val)) = body.split_once('=') else {
            return Err(DeployError::Invalid);
        };
        let key = raw_key.trim();
        let value = strip_matching_quotes(raw_val.trim())?;
        match key {
            "AWS_ACCESS_KEY_ID" | "aws_access_key_id" | "access_key_id" => {
                access_key_id = Some(Zeroizing::new(value.to_owned()));
            }
            "AWS_SECRET_ACCESS_KEY" | "aws_secret_access_key" | "secret_access_key" => {
                secret_access_key = Some(Zeroizing::new(value.to_owned()));
            }
            "AWS_SESSION_TOKEN" | "aws_session_token" | "session_token" => {
                session_token = Some(Zeroizing::new(value.to_owned()));
            }
            _ => {}
        }
    }

    build_credentials(access_key_id, secret_access_key, session_token)
}

fn strip_export_prefix(line: &str) -> &str {
    if let Some(rest) = line.strip_prefix("export")
        && rest.starts_with([' ', '\t'])
    {
        return rest.trim_start();
    }
    line
}

fn strip_matching_quotes(value: &str) -> Result<&str, DeployError> {
    let bytes = value.as_bytes();
    if bytes.len() >= 2
        && ((bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\''))
    {
        return Ok(&value[1..value.len() - 1]);
    }
    if bytes.first().is_some_and(|&b| b == b'"' || b == b'\'')
        || bytes.last().is_some_and(|&b| b == b'"' || b == b'\'')
    {
        return Err(DeployError::Invalid);
    }
    Ok(value)
}

fn build_credentials(
    access_key_id: Option<Zeroizing<String>>,
    secret_access_key: Option<Zeroizing<String>>,
    session_token: Option<Zeroizing<String>>,
) -> Result<AwsCredentials, DeployError> {
    let access_key_id = access_key_id.ok_or(DeployError::Invalid)?;
    let secret_access_key = secret_access_key.ok_or(DeployError::Invalid)?;
    if !is_valid_secret_token(&access_key_id, MAX_ACCESS_KEY_BYTES)
        || !is_valid_secret_token(&secret_access_key, MAX_SECRET_KEY_BYTES)
    {
        return Err(DeployError::Invalid);
    }
    let session_token = match session_token {
        Some(token) if token.is_empty() => None,
        Some(token) => {
            if !is_valid_secret_token(&token, MAX_SESSION_TOKEN_BYTES) {
                return Err(DeployError::Invalid);
            }
            Some(token)
        }
        None => None,
    };
    Ok(AwsCredentials {
        access_key_id,
        secret_access_key,
        session_token,
    })
}

fn is_valid_secret_token(value: &str, max_len: usize) -> bool {
    !value.is_empty() && value.len() <= max_len && value.bytes().all(|byte| byte.is_ascii_graphic())
}
