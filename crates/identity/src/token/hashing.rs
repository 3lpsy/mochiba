use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use super::model::ensure_token;
use crate::IdentityError;

#[derive(Clone)]
pub struct TokenHash([u8; 32]);

impl TokenHash {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, IdentityError> {
        Ok(Self(bytes.try_into().map_err(|_| IdentityError::Invalid)?))
    }
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }
}

impl std::fmt::Debug for TokenHash {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("[REDACTED TOKEN HASH]")
    }
}

pub fn token_hash(token: &str) -> Result<TokenHash, IdentityError> {
    ensure_token(token)?;
    let mut hasher = Sha256::new();
    hasher.update(b"gatehouse-token-v1\0");
    hasher.update(token.as_bytes());
    Ok(TokenHash(hasher.finalize().into()))
}

pub fn is_token_match(token: &str, expected: &TokenHash) -> bool {
    token_hash(token).is_ok_and(|actual| bool::from(actual.0.ct_eq(&expected.0)))
}
