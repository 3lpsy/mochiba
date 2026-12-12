use std::fmt;

use serde::Deserialize;
use zeroize::Zeroize;

use crate::{EnvironmentVariables, RuntimeError, SecretString};

const MAX_BEDROCK_CREDENTIAL_BYTES: usize = 65_536;
const MAX_BEARER_TOKEN_BYTES: usize = 16_384;
const MAX_ACCESS_KEY_ID_BYTES: usize = 128;
const MAX_SECRET_ACCESS_KEY_BYTES: usize = 1_024;
const MAX_SESSION_TOKEN_BYTES: usize = 16_384;

/// Validated AWS Bedrock credential payload ready for secret process environment delivery.
#[derive(Clone, PartialEq, Eq)]
pub enum BedrockCredential {
    BearerToken(SecretString),
    StaticKeys {
        access_key_id: SecretString,
        secret_access_key: SecretString,
        session_token: Option<SecretString>,
    },
}

impl fmt::Debug for BedrockCredential {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("BedrockCredential([REDACTED])")
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAwsCredentials {
    access_key_id: String,
    secret_access_key: String,
    #[serde(default)]
    session_token: Option<String>,
}

impl Drop for RawAwsCredentials {
    fn drop(&mut self) {
        self.access_key_id.zeroize();
        self.secret_access_key.zeroize();
        if let Some(token) = &mut self.session_token {
            token.zeroize();
        }
    }
}

impl BedrockCredential {
    /// Parse a Bedrock bearer token or AWS static/session credentials JSON without leaking secrets.
    pub fn parse(secret: &SecretString) -> Result<Self, RuntimeError> {
        let raw = secret.expose_secret();
        if raw.is_empty() || raw.len() > MAX_BEDROCK_CREDENTIAL_BYTES || raw.contains('\0') {
            return Err(invalid());
        }
        let trimmed = raw.trim();
        if trimmed.starts_with('{') {
            let mut parsed: RawAwsCredentials =
                serde_json::from_str(trimmed).map_err(|_| invalid())?;
            ensure_token(&parsed.access_key_id, MAX_ACCESS_KEY_ID_BYTES)?;
            ensure_token(&parsed.secret_access_key, MAX_SECRET_ACCESS_KEY_BYTES)?;
            if let Some(token) = &parsed.session_token {
                ensure_token(token, MAX_SESSION_TOKEN_BYTES)?;
            }
            return Ok(Self::StaticKeys {
                access_key_id: SecretString::new(std::mem::take(&mut parsed.access_key_id)),
                secret_access_key: SecretString::new(std::mem::take(&mut parsed.secret_access_key)),
                session_token: parsed.session_token.take().map(SecretString::new),
            });
        }
        if raw.starts_with('[') {
            return Err(invalid());
        }
        ensure_token(raw, MAX_BEARER_TOKEN_BYTES)?;
        Ok(Self::BearerToken(secret.clone()))
    }

    pub fn apply_to(&self, environment: &mut EnvironmentVariables) -> Result<(), RuntimeError> {
        match self {
            Self::BearerToken(token) => {
                environment.insert_secret("AWS_BEARER_TOKEN_BEDROCK", token.expose_secret())
            }
            Self::StaticKeys {
                access_key_id,
                secret_access_key,
                session_token,
            } => {
                environment.insert_secret("AWS_ACCESS_KEY_ID", access_key_id.expose_secret())?;
                environment
                    .insert_secret("AWS_SECRET_ACCESS_KEY", secret_access_key.expose_secret())?;
                if let Some(token) = session_token {
                    environment.insert_secret("AWS_SESSION_TOKEN", token.expose_secret())?;
                }
                Ok(())
            }
        }
    }
}

fn ensure_token(value: &str, limit: usize) -> Result<(), RuntimeError> {
    if value.is_empty() || value.len() > limit || !value.bytes().all(|byte| byte.is_ascii_graphic())
    {
        return Err(invalid());
    }
    Ok(())
}

fn invalid() -> RuntimeError {
    RuntimeError::invalid(
        "bedrock_credential",
        "expected a Bedrock bearer token or AWS credentials JSON object",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bearer_token_and_redacts_debug() {
        let credential =
            BedrockCredential::parse(&SecretString::new("bedrock-bearer-secret")).unwrap();
        assert!(!format!("{credential:?}").contains("bedrock-bearer-secret"));
        let mut env = EnvironmentVariables::default();
        credential.apply_to(&mut env).unwrap();
        let pairs: Vec<_> = env
            .iter()
            .map(|(k, v)| (k, v.expose(), v.is_secret()))
            .collect();
        assert_eq!(
            pairs,
            vec![("AWS_BEARER_TOKEN_BEDROCK", "bedrock-bearer-secret", true)]
        );
    }

    #[test]
    fn parses_static_and_session_aws_credentials_json() {
        let raw = r#"{"access_key_id":"AKIAEXAMPLEKEY123456","secret_access_key":"secret/key+value=","session_token":"session-tok-123"}"#;
        let credential = BedrockCredential::parse(&SecretString::new(raw)).unwrap();
        assert!(!format!("{credential:?}").contains("AKIAEXAMPLEKEY123456"));
        let mut env = EnvironmentVariables::default();
        credential.apply_to(&mut env).unwrap();
        let pairs: Vec<_> = env
            .iter()
            .map(|(k, v)| (k, v.expose(), v.is_secret()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("AWS_ACCESS_KEY_ID", "AKIAEXAMPLEKEY123456", true),
                ("AWS_SECRET_ACCESS_KEY", "secret/key+value=", true),
                ("AWS_SESSION_TOKEN", "session-tok-123", true),
            ]
        );

        let without_session =
            r#"{"access_key_id":"AKIAEXAMPLEKEY123456","secret_access_key":"secret/key+value="}"#;
        let credential = BedrockCredential::parse(&SecretString::new(without_session)).unwrap();
        let mut env = EnvironmentVariables::default();
        credential.apply_to(&mut env).unwrap();
        assert_eq!(env.len(), 2);
    }

    #[test]
    fn rejects_malformed_or_unknown_bedrock_credentials() {
        for bad in [
            "",
            "token with space",
            "[]",
            "{}",
            r#"{"access_key_id":"AKIA1234567890123456"}"#,
            r#"{"access_key_id":"","secret_access_key":"abc"}"#,
            r#"{"access_key_id":"AKIA1234567890123456","secret_access_key":"abc","session_token":""}"#,
            r#"{"access_key_id":"AKIA1234567890123456","secret_access_key":"abc","extra":"nope"}"#,
            "token\nnewline",
        ] {
            assert!(
                BedrockCredential::parse(&SecretString::new(bad)).is_err(),
                "expected invalid: {bad:?}"
            );
        }
    }
}
