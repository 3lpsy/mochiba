use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ring::rand::SystemRandom;
use ring::signature::{EcdsaKeyPair, Ed25519KeyPair, KeyPair};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use super::key::{
    InnerKey, SshSigningKey, encode_ed25519_public_blob, encode_p256_public_blob,
    signing_ecdsa_alg, ssh_fingerprint_sha256,
};
use super::wire::{SshReader, strip_leading_zeros};
use crate::EgressError;

const OPENSSH_KEY_MAGIC: &[u8] = b"openssh-key-v1\0";

/// Unwraps JSON `GitCredentialValue::SshKey { private_key }` into a zeroizing PEM string.
pub(super) fn unwrap_ssh_secret_pem(raw: &str) -> Result<Zeroizing<String>, EgressError> {
    let trimmed = raw.trim();
    if trimmed.starts_with('{') {
        let value: serde_json::Value = serde_json::from_str(trimmed)
            .map_err(|_| EgressError::SshProtocol("invalid JSON SSH key secret".into()))?;
        if let Some(kind) = value
            .get("kind")
            .or_else(|| value.get("type"))
            .and_then(|v| v.as_str())
            && kind != "ssh_key"
        {
            return Err(EgressError::SshProtocol(
                "Git credential JSON is not an ssh_key".into(),
            ));
        }
        let pem = value
            .get("private_key")
            .and_then(|v| v.as_str())
            .ok_or_else(|| EgressError::SshProtocol("missing private_key in SSH secret".into()))?;
        return Ok(Zeroizing::new(pem.to_owned()));
    }
    Ok(Zeroizing::new(trimmed.to_owned()))
}

pub(super) fn parse_openssh_private_key(pem: &str) -> Result<SshSigningKey, EgressError> {
    let raw = Zeroizing::new(decode_pem_body(pem)?);
    if !raw.starts_with(OPENSSH_KEY_MAGIC) {
        return Err(EgressError::SshProtocol(
            "invalid openssh-key-v1 header".into(),
        ));
    }
    let mut r = SshReader::new(&raw[OPENSSH_KEY_MAGIC.len()..]);
    let cipher = r.read_str()?;
    let kdf = r.read_str()?;
    let _kdf_opts = r.read_bytes()?;
    if cipher != "none" || kdf != "none" {
        return Err(EgressError::SshProtocol(
            "encrypted OpenSSH private keys are not supported in egress slots".into(),
        ));
    }
    if r.read_u32()? != 1 {
        return Err(EgressError::SshProtocol(
            "expected exactly 1 SSH key".into(),
        ));
    }
    let _pub_blob_outer = r.read_bytes()?;
    let priv_section = r.read_bytes()?;
    let mut pr = SshReader::new(priv_section);
    if pr.read_u32()? != pr.read_u32()? {
        return Err(EgressError::SshProtocol(
            "OpenSSH private key checkint mismatch".into(),
        ));
    }
    match pr.read_str()? {
        "ssh-ed25519" => {
            let pub_bytes = pr.read_bytes()?;
            let priv_bytes = pr.read_bytes()?;
            if pub_bytes.len() != 32 || priv_bytes.len() != 64 {
                return Err(EgressError::SshProtocol(
                    "invalid Ed25519 key lengths".into(),
                ));
            }
            let kp = Ed25519KeyPair::from_seed_and_public_key(&priv_bytes[..32], pub_bytes)
                .map_err(|_| EgressError::SshProtocol("invalid Ed25519 key pair".into()))?;
            let pub_blob = encode_ed25519_public_blob(pub_bytes);
            let fingerprint = ssh_fingerprint_sha256(&pub_blob);
            Ok(SshSigningKey {
                inner: InnerKey::Ed25519(kp),
                key_type: "ssh-ed25519",
                public_blob: pub_blob,
                fingerprint,
            })
        }
        "ecdsa-sha2-nistp256" => {
            if pr.read_str()? != "nistp256" {
                return Err(EgressError::SshProtocol("unsupported ECDSA curve".into()));
            }
            let pub_point = pr.read_bytes()?;
            let scalar = Zeroizing::new(left_pad_32(strip_leading_zeros(pr.read_bytes()?))?);
            if pub_point.len() != 65 || pub_point[0] != 0x04 {
                return Err(EgressError::SshProtocol(
                    "expected uncompressed 65-byte P-256 public point".into(),
                ));
            }
            let pkcs8 = Zeroizing::new(build_p256_pkcs8(&scalar, pub_point));
            let rng = SystemRandom::new();
            let kp = EcdsaKeyPair::from_pkcs8(signing_ecdsa_alg(), &pkcs8, &rng)
                .map_err(|_| EgressError::SshProtocol("invalid P-256 key pair".into()))?;
            if !bool::from(kp.public_key().as_ref().ct_eq(pub_point)) {
                return Err(EgressError::SshProtocol(
                    "P-256 public point mismatch".into(),
                ));
            }
            let pub_blob = encode_p256_public_blob(pub_point);
            let fingerprint = ssh_fingerprint_sha256(&pub_blob);
            Ok(SshSigningKey {
                inner: InnerKey::EcdsaP256(kp),
                key_type: "ecdsa-sha2-nistp256",
                public_blob: pub_blob,
                fingerprint,
            })
        }
        "ssh-rsa" => Err(EgressError::SshProtocol(
            "RSA client private keys are not supported; use ssh-ed25519 or ecdsa-sha2-nistp256"
                .into(),
        )),
        other => Err(EgressError::SshProtocol(format!(
            "unsupported OpenSSH client key type: {other}"
        ))),
    }
}

pub(super) fn parse_pkcs8_private_key(pem: &str) -> Result<SshSigningKey, EgressError> {
    let der = Zeroizing::new(decode_pem_body(pem)?);
    if let Ok(kp) = Ed25519KeyPair::from_pkcs8(&der) {
        let pub_blob = encode_ed25519_public_blob(kp.public_key().as_ref());
        let fingerprint = ssh_fingerprint_sha256(&pub_blob);
        return Ok(SshSigningKey {
            inner: InnerKey::Ed25519(kp),
            key_type: "ssh-ed25519",
            public_blob: pub_blob,
            fingerprint,
        });
    }
    let rng = SystemRandom::new();
    if let Ok(kp) = EcdsaKeyPair::from_pkcs8(signing_ecdsa_alg(), &der, &rng) {
        let pub_blob = encode_p256_public_blob(kp.public_key().as_ref());
        let fingerprint = ssh_fingerprint_sha256(&pub_blob);
        return Ok(SshSigningKey {
            inner: InnerKey::EcdsaP256(kp),
            key_type: "ecdsa-sha2-nistp256",
            public_blob: pub_blob,
            fingerprint,
        });
    }
    Err(EgressError::SshProtocol(
        "PKCS#8 key must be Ed25519 or ECDSA P-256 (RSA client keys are unsupported)".into(),
    ))
}

fn decode_pem_body(pem: &str) -> Result<Vec<u8>, EgressError> {
    let b64 = Zeroizing::new(
        pem.lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with("-----"))
            .collect::<String>(),
    );
    STANDARD
        .decode(b64.as_bytes())
        .map_err(|_| EgressError::SshProtocol("invalid base64 in PEM private key".into()))
}

pub(super) fn left_pad_32(bytes: &[u8]) -> Result<[u8; 32], EgressError> {
    if bytes.len() > 32 {
        return Err(EgressError::SshProtocol("scalar exceeds 32 bytes".into()));
    }
    let mut out = [0_u8; 32];
    out[32 - bytes.len()..].copy_from_slice(bytes);
    Ok(out)
}

fn build_p256_pkcs8(scalar: &[u8; 32], pub_point: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(138);
    out.extend_from_slice(&[
        0x30, 0x81, 0x87, 0x02, 0x01, 0x00, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d,
        0x02, 0x01, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x04, 0x6d, 0x30,
        0x6b, 0x02, 0x01, 0x01, 0x04, 0x20,
    ]);
    out.extend_from_slice(scalar);
    out.extend_from_slice(&[0xa1, 0x44, 0x03, 0x42, 0x00]);
    out.extend_from_slice(pub_point);
    out
}

pub(super) fn parse_asn1_ecdsa_sig(der: &[u8]) -> Result<(&[u8], &[u8]), EgressError> {
    if der.len() < 8 || der[0] != 0x30 {
        return Err(EgressError::SshProtocol(
            "invalid ASN.1 ECDSA signature".into(),
        ));
    }
    let mut pos = 2;
    if der[1] & 0x80 != 0 {
        pos = 2 + usize::from(der[1] & 0x7f);
    }
    if der.get(pos) != Some(&0x02) {
        return Err(EgressError::SshProtocol(
            "missing r INTEGER in ECDSA sig".into(),
        ));
    }
    let r_len = usize::from(*der.get(pos + 1).ok_or_else(sig_err)?);
    let r = der.get(pos + 2..pos + 2 + r_len).ok_or_else(sig_err)?;
    pos = pos + 2 + r_len;
    if der.get(pos) != Some(&0x02) {
        return Err(EgressError::SshProtocol(
            "missing s INTEGER in ECDSA sig".into(),
        ));
    }
    let s_len = usize::from(*der.get(pos + 1).ok_or_else(sig_err)?);
    let s = der.get(pos + 2..pos + 2 + s_len).ok_or_else(sig_err)?;
    Ok((r, s))
}

fn sig_err() -> EgressError {
    EgressError::SshProtocol("truncated ASN.1 ECDSA signature".into())
}
