use crate::{LaunchSpec, RuntimeError, RuntimeIdentity, SecretString};
use gatehouse_wire::HarnessKind;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HarnessAuthFile {
    pub harness: HarnessKind,
    pub content: SecretString,
}
impl HarnessAuthFile {
    pub fn ensure_valid(&self) -> Result<(), RuntimeError> {
        let value = self.content.expose_secret();
        if value.len() > 65_536 {
            return Err(invalid());
        }
        let valid = match self.harness {
            HarnessKind::Claude => {
                serde_json::from_str::<ClaudeAuth<'_>>(value).is_ok_and(|auth| {
                    !auth.oauth.access_token.is_empty()
                        && auth.oauth.scopes.contains(&"user:inference")
                })
            }
            HarnessKind::Codex => serde_json::from_str::<CodexAuth<'_>>(value).is_ok_and(|auth| {
                !auth.tokens.access_token.is_empty()
                    && auth.openai_api_key.is_none()
                    && auth.auth_mode.is_none_or(|mode| mode == "chatgpt")
            }),
            HarnessKind::OpenCode | HarnessKind::Antigravity | HarnessKind::Acp => false,
        };
        if !valid {
            return Err(invalid());
        }
        Ok(())
    }
}
#[derive(Deserialize)]
struct ClaudeAuth<'a> {
    #[serde(rename = "claudeAiOauth", borrow)]
    oauth: ClaudeTokens<'a>,
}
#[derive(Deserialize)]
struct ClaudeTokens<'a> {
    #[serde(rename = "accessToken")]
    access_token: &'a str,
    #[serde(borrow)]
    scopes: Vec<&'a str>,
}
#[derive(Deserialize)]
struct CodexAuth<'a> {
    #[serde(default, rename = "OPENAI_API_KEY")]
    openai_api_key: Option<&'a str>,
    #[serde(default)]
    auth_mode: Option<&'a str>,
    #[serde(borrow)]
    tokens: CodexTokens<'a>,
}
#[derive(Deserialize)]
struct CodexTokens<'a> {
    access_token: &'a str,
}
fn invalid() -> RuntimeError {
    RuntimeError::invalid(
        "auth_file",
        "expected a supported native subscription auth JSON object",
    )
}

/// Compute the SHA-256 digest of a native auth payload for refresh detection.
pub fn auth_file_digest(content: &SecretString) -> [u8; 32] {
    Sha256::digest(content.expose_secret().as_bytes()).into()
}

/// Write a private snapshot to the isolated native home for the session.
pub fn prepare_auth_files(spec: &LaunchSpec) -> Result<(), RuntimeError> {
    if spec.auth_files.is_empty() {
        return Ok(());
    }
    spec.ensure_valid()?;
    #[cfg(unix)]
    {
        unix::prepare(spec)
    }
    #[cfg(not(unix))]
    {
        Err(RuntimeError::Unsupported(
            "native auth files on this platform",
        ))
    }
}

/// Safely read a modified native auth snapshot from the isolated session home.
/// Returns `Ok(None)` when the staged file is unchanged from `initial_digest`.
pub fn read_refreshed_auth_file(
    home: &Path,
    identity: &RuntimeIdentity,
    harness: HarnessKind,
    initial_digest: &[u8; 32],
) -> Result<Option<HarnessAuthFile>, RuntimeError> {
    #[cfg(unix)]
    {
        unix::read_refreshed(home, identity, harness, initial_digest)
    }
    #[cfg(not(unix))]
    {
        let _ = (home, identity, harness, initial_digest);
        Err(RuntimeError::Unsupported(
            "native auth files on this platform",
        ))
    }
}
#[cfg(all(test, unix))]
#[path = "auth_file/tests.rs"]
mod tests;
#[cfg(unix)]
#[path = "auth_file/unix.rs"]
mod unix;
