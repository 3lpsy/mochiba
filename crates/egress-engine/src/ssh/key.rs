use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use ring::rand::SystemRandom;
use ring::signature::{
    self, ECDSA_P256_SHA256_ASN1_SIGNING, ECDSA_P256_SHA256_FIXED, ED25519, EcdsaKeyPair,
    Ed25519KeyPair, RSA_PKCS1_2048_8192_SHA256, RSA_PKCS1_2048_8192_SHA512, RsaPublicKeyComponents,
    UnparsedPublicKey,
};
use sha2::{Digest, Sha256};

use super::key_parse::{
    left_pad_32, parse_asn1_ecdsa_sig, parse_openssh_private_key, parse_pkcs8_private_key,
    unwrap_ssh_secret_pem,
};
use super::wire::{SshReader, SshWriter, strip_leading_zeros};
use crate::EgressError;

pub(super) enum InnerKey {
    Ed25519(Ed25519KeyPair),
    EcdsaP256(EcdsaKeyPair),
}

/// In-memory SSH signing key backed by `ring` (supports `ssh-ed25519` and `ecdsa-sha2-nistp256`).
pub struct SshSigningKey {
    pub(super) inner: InnerKey,
    pub(super) key_type: &'static str,
    pub(super) public_blob: Vec<u8>,
    pub(super) fingerprint: String,
}

impl std::fmt::Debug for SshSigningKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SshSigningKey")
            .field("key_type", &self.key_type)
            .field("fingerprint", &self.fingerprint)
            .finish_non_exhaustive()
    }
}

impl SshSigningKey {
    /// Parses unencrypted OpenSSH/PKCS#8 PEM or Vault `GitCredentialValue::SshKey` JSON.
    pub fn from_pem(pem_or_json: &str) -> Result<Self, EgressError> {
        let pem = unwrap_ssh_secret_pem(pem_or_json)?;
        let trimmed = pem.trim();
        if trimmed.contains("BEGIN OPENSSH PRIVATE KEY") {
            parse_openssh_private_key(trimmed)
        } else if trimmed.contains("BEGIN PRIVATE KEY") {
            parse_pkcs8_private_key(trimmed)
        } else {
            Err(EgressError::SshProtocol(
                "unsupported private key format; provide unencrypted OpenSSH or PKCS#8 PEM".into(),
            ))
        }
    }

    pub fn key_type(&self) -> &'static str {
        self.key_type
    }

    pub fn public_blob(&self) -> &[u8] {
        &self.public_blob
    }

    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// Produces an RFC 4253 / RFC 5656 SSH wire signature blob over `data`.
    pub fn sign(&self, data: &[u8]) -> Result<Vec<u8>, EgressError> {
        match &self.inner {
            InnerKey::Ed25519(kp) => {
                let sig = kp.sign(data);
                let mut w = SshWriter::new();
                w.write_str("ssh-ed25519");
                w.write_bytes(sig.as_ref());
                Ok(w.into_bytes())
            }
            InnerKey::EcdsaP256(kp) => {
                let rng = SystemRandom::new();
                let der = kp
                    .sign(&rng, data)
                    .map_err(|_| EgressError::SshProtocol("ECDSA signing failed".into()))?;
                let (r, s) = parse_asn1_ecdsa_sig(der.as_ref())?;
                let mut inner = SshWriter::new();
                inner.write_mpint(r);
                inner.write_mpint(s);
                let mut w = SshWriter::new();
                w.write_str("ecdsa-sha2-nistp256");
                w.write_bytes(&inner.into_bytes());
                Ok(w.into_bytes())
            }
        }
    }
}

/// Parses an OpenSSH `authorized_keys` line (`<type> <base64> [comment]`) into `(key_type, blob)`.
pub(crate) fn parse_openssh_public_key(line: &str) -> Result<(String, Vec<u8>), EgressError> {
    let mut parts = line.split_whitespace();
    let key_type = parts
        .next()
        .ok_or_else(|| EgressError::SshProtocol("missing SSH public key type".into()))?;
    let b64 = parts
        .next()
        .ok_or_else(|| EgressError::SshProtocol("missing SSH public key blob".into()))?;
    let blob = STANDARD
        .decode(b64.as_bytes())
        .map_err(|_| EgressError::SshProtocol("invalid base64 SSH public key".into()))?;
    let mut r = SshReader::new(&blob);
    let inner_type = r.read_str()?;
    if inner_type != key_type {
        return Err(EgressError::SshProtocol(
            "SSH public key type header mismatches wire blob".into(),
        ));
    }
    Ok((key_type.to_owned(), blob))
}

/// Computes OpenSSH `SHA256:<base64>` fingerprint for a public key wire blob.
pub fn ssh_fingerprint_sha256(public_blob: &[u8]) -> String {
    let digest = Sha256::digest(public_blob);
    format!("SHA256:{}", STANDARD_NO_PAD.encode(digest))
}

/// Verifies an SSH wire signature blob against a raw SSH public key blob (rejects RSA SHA-1).
pub fn verify_ssh_signature(
    public_key_blob: &[u8],
    data: &[u8],
    sig_blob: &[u8],
) -> Result<(), EgressError> {
    let mut kr = SshReader::new(public_key_blob);
    let key_alg = kr.read_str()?;
    let mut sr = SshReader::new(sig_blob);
    let sig_alg = sr.read_str()?;
    let sig_bytes = sr.read_bytes()?;
    if !sr.is_empty() {
        return Err(EgressError::SshProtocol(
            "trailing bytes in SSH signature blob".into(),
        ));
    }
    match key_alg {
        "ssh-ed25519" => {
            if sig_alg != "ssh-ed25519" {
                return Err(EgressError::SshProtocol(
                    "signature algorithm mismatch".into(),
                ));
            }
            let pub_bytes = kr.read_bytes()?;
            if !kr.is_empty() {
                return Err(EgressError::SshProtocol(
                    "trailing bytes in Ed25519 public key blob".into(),
                ));
            }
            UnparsedPublicKey::new(&ED25519, pub_bytes)
                .verify(data, sig_bytes)
                .map_err(|_| {
                    EgressError::SshProtocol("Ed25519 signature verification failed".into())
                })
        }
        "ecdsa-sha2-nistp256" => {
            if sig_alg != "ecdsa-sha2-nistp256" {
                return Err(EgressError::SshProtocol("ECDSA algorithm mismatch".into()));
            }
            let curve = kr.read_str()?;
            if curve != "nistp256" {
                return Err(EgressError::SshProtocol("unsupported ECDSA curve".into()));
            }
            let point = kr.read_bytes()?;
            if !kr.is_empty() {
                return Err(EgressError::SshProtocol(
                    "trailing bytes in ECDSA public key blob".into(),
                ));
            }
            let mut r_s = SshReader::new(sig_bytes);
            let r = left_pad_32(strip_leading_zeros(r_s.read_bytes()?))?;
            let s = left_pad_32(strip_leading_zeros(r_s.read_bytes()?))?;
            if !r_s.is_empty() {
                return Err(EgressError::SshProtocol(
                    "trailing ECDSA signature bytes".into(),
                ));
            }
            let mut fixed = [0_u8; 64];
            fixed[..32].copy_from_slice(&r);
            fixed[32..].copy_from_slice(&s);
            UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, point)
                .verify(data, &fixed)
                .map_err(|_| {
                    EgressError::SshProtocol("ECDSA P-256 signature verification failed".into())
                })
        }
        "ssh-rsa" => {
            let e = strip_leading_zeros(kr.read_bytes()?);
            let n = strip_leading_zeros(kr.read_bytes()?);
            if !kr.is_empty() {
                return Err(EgressError::SshProtocol(
                    "trailing bytes in RSA public key blob".into(),
                ));
            }
            let alg: &'static signature::RsaParameters = match sig_alg {
                "rsa-sha2-256" => &RSA_PKCS1_2048_8192_SHA256,
                "rsa-sha2-512" => &RSA_PKCS1_2048_8192_SHA512,
                "ssh-rsa" => {
                    return Err(EgressError::SshProtocol(
                        "RSA SHA-1 signatures are rejected".into(),
                    ));
                }
                _ => {
                    return Err(EgressError::SshProtocol(
                        "unsupported RSA signature algorithm".into(),
                    ));
                }
            };
            RsaPublicKeyComponents { n, e }
                .verify(alg, data, sig_bytes)
                .map_err(|_| EgressError::SshProtocol("RSA signature verification failed".into()))
        }
        other => Err(EgressError::SshProtocol(format!(
            "unsupported SSH public key algorithm: {other}"
        ))),
    }
}

pub(crate) fn encode_ed25519_public_blob(pub_bytes: &[u8]) -> Vec<u8> {
    let mut w = SshWriter::new();
    w.write_str("ssh-ed25519");
    w.write_bytes(pub_bytes);
    w.into_bytes()
}

pub(crate) fn encode_p256_public_blob(pub_point: &[u8]) -> Vec<u8> {
    let mut w = SshWriter::new();
    w.write_str("ecdsa-sha2-nistp256");
    w.write_str("nistp256");
    w.write_bytes(pub_point);
    w.into_bytes()
}

pub(super) fn signing_ecdsa_alg() -> &'static ring::signature::EcdsaSigningAlgorithm {
    &ECDSA_P256_SHA256_ASN1_SIGNING
}
