use crate::{SealedEnvelope, Vault, VaultError};
use zeroize::Zeroizing;

impl Vault {
    /// Encrypts bounded sensitive bytes under the Vault master key with caller-provided AAD.
    pub fn seal_bytes(&self, aad: &[u8], plaintext: &[u8]) -> Result<SealedEnvelope, VaultError> {
        if plaintext.is_empty() || plaintext.len() > 65_536 {
            return Err(VaultError::Invalid("sealed payload out of bounds"));
        }
        self.key.encrypt(aad, plaintext)
    }

    /// Decrypts a sealed envelope authenticated with the matching AAD.
    pub fn unseal_bytes(
        &self,
        aad: &[u8],
        sealed: &SealedEnvelope,
    ) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        self.key.decrypt(aad, sealed)
    }
}
