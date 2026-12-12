use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ring::hmac;
use subtle::ConstantTimeEq;

use super::key::{ssh_fingerprint_sha256, verify_ssh_signature};
use super::wire::{SshReader, SshWriter};
use crate::EgressError;

const SSH2_CERT_TYPE_HOST: u32 = 2;

#[derive(Debug, Clone)]
enum HostPattern {
    Exact(String),
    Hashed { salt: Vec<u8>, digest: Vec<u8> },
}

#[derive(Debug, Clone)]
struct KnownHostEntry {
    is_cert_authority: bool,
    patterns: Vec<HostPattern>,
    key_blob: Vec<u8>,
}

/// Pinned OpenSSH `known_hosts` trust store (supports exact, hashed `|1|`, and `@cert-authority`).
#[derive(Debug, Clone, Default)]
pub struct KnownHosts {
    entries: Vec<KnownHostEntry>,
}

impl KnownHosts {
    /// Parses pinned `known_hosts` lines; rejects wildcards, `@revoked`, and key-type mismatches.
    pub fn parse(text: &str) -> Result<Self, EgressError> {
        let mut entries = Vec::new();
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut parts = line.split_whitespace();
            let Some(first) = parts.next() else {
                continue;
            };
            let (is_cert_authority, hosts_field) = if first == "@cert-authority" {
                let h = parts.next().ok_or_else(|| {
                    EgressError::InvalidPolicy("missing host column after @cert-authority".into())
                })?;
                (true, h)
            } else if first.starts_with('@') {
                return Err(EgressError::InvalidPolicy(
                    "unsupported marker in pinned known_hosts".into(),
                ));
            } else {
                (false, first)
            };
            let key_type = parts.next().ok_or_else(|| {
                EgressError::InvalidPolicy("missing key type in known_hosts".into())
            })?;
            if !matches!(key_type, "ssh-ed25519" | "ssh-rsa" | "ecdsa-sha2-nistp256") {
                return Err(EgressError::InvalidPolicy(format!(
                    "unsupported known_hosts key type: {key_type}"
                )));
            }
            let b64_blob = parts.next().ok_or_else(|| {
                EgressError::InvalidPolicy("missing key blob in known_hosts".into())
            })?;
            let key_blob = STANDARD.decode(b64_blob.as_bytes()).map_err(|_| {
                EgressError::InvalidPolicy("invalid base64 key in known_hosts".into())
            })?;
            let blob_alg = SshReader::new(&key_blob)
                .read_str()
                .map_err(|_| EgressError::InvalidPolicy("malformed SSH key blob".into()))?;
            if blob_alg != key_type {
                return Err(EgressError::InvalidPolicy(
                    "known_hosts key type column does not match key blob".into(),
                ));
            }
            let patterns = parse_host_patterns(hosts_field)?;
            entries.push(KnownHostEntry {
                is_cert_authority,
                patterns,
                key_blob,
            });
        }
        Ok(Self { entries })
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns all `SHA256:...` fingerprints present in this `known_hosts` set.
    pub fn fingerprints(&self) -> Vec<String> {
        self.entries
            .iter()
            .map(|e| ssh_fingerprint_sha256(&e.key_blob))
            .collect()
    }

    /// Verifies a presented server host key or OpenSSH host cert and returns the raw host key blob.
    pub fn verify_host_key(
        &self,
        host: &str,
        port: u16,
        presented_blob: &[u8],
        now_unix_secs: u64,
    ) -> Result<Vec<u8>, EgressError> {
        let mut r = SshReader::new(presented_blob);
        let key_type = r.read_str()?;
        if key_type.ends_with("-cert-v01@openssh.com") {
            return self.verify_host_certificate(
                host,
                port,
                presented_blob,
                key_type,
                now_unix_secs,
            );
        }
        let matched = self.entries.iter().any(|entry| {
            !entry.is_cert_authority
                && is_entry_matching_host(entry, host, port)
                && bool::from(entry.key_blob.as_slice().ct_eq(presented_blob))
        });
        if !matched {
            return Err(EgressError::SshProtocol(format!(
                "host key for {host}:{port} is not pinned in known_hosts"
            )));
        }
        Ok(presented_blob.to_vec())
    }

    fn verify_host_certificate(
        &self,
        host: &str,
        port: u16,
        cert_blob: &[u8],
        cert_type_name: &str,
        now_unix_secs: u64,
    ) -> Result<Vec<u8>, EgressError> {
        let mut r = SshReader::new(cert_blob);
        let _alg = r.read_str()?;
        let _nonce = r.read_bytes()?;
        let inner_key_blob = match cert_type_name {
            "ssh-ed25519-cert-v01@openssh.com" => {
                let pk = r.read_bytes()?;
                let mut w = SshWriter::new();
                w.write_str("ssh-ed25519");
                w.write_bytes(pk);
                w.into_bytes()
            }
            "ecdsa-sha2-nistp256-cert-v01@openssh.com" => {
                let curve = r.read_str()?;
                let q = r.read_bytes()?;
                let mut w = SshWriter::new();
                w.write_str("ecdsa-sha2-nistp256");
                w.write_str(curve);
                w.write_bytes(q);
                w.into_bytes()
            }
            "ssh-rsa-cert-v01@openssh.com" => {
                let e = r.read_bytes()?;
                let n = r.read_bytes()?;
                let mut w = SshWriter::new();
                w.write_str("ssh-rsa");
                w.write_bytes(e);
                w.write_bytes(n);
                w.into_bytes()
            }
            _ => {
                return Err(EgressError::SshProtocol(format!(
                    "unsupported SSH host cert type: {cert_type_name}"
                )));
            }
        };
        let _serial = r.read_u64()?;
        if r.read_u32()? != SSH2_CERT_TYPE_HOST {
            return Err(EgressError::SshProtocol(
                "SSH certificate is not a host certificate".into(),
            ));
        }
        let _key_id = r.read_str()?;
        let principals_raw = r.read_bytes()?;
        let valid_after = r.read_u64()?;
        let valid_before = r.read_u64()?;
        let critical_options = r.read_bytes()?;
        let _extensions = r.read_bytes()?;
        let _reserved = r.read_bytes()?;
        let ca_key_blob = r.read_bytes()?;
        let signed_len = r.offset();
        let sig_blob = r.read_bytes()?;
        if !r.is_empty() {
            return Err(EgressError::SshProtocol(
                "trailing bytes in SSH host certificate".into(),
            ));
        }
        if now_unix_secs < valid_after || now_unix_secs >= valid_before {
            return Err(EgressError::SshProtocol(
                "SSH host certificate expired".into(),
            ));
        }
        if !critical_options.is_empty() {
            return Err(EgressError::SshProtocol(
                "SSH host certificate contains unsupported critical options".into(),
            ));
        }
        if !is_host_in_principals(principals_raw, host)? {
            return Err(EgressError::SshProtocol(
                "SSH host certificate principals do not match host".into(),
            ));
        }
        let ca_trusted = self.entries.iter().any(|entry| {
            entry.is_cert_authority
                && is_entry_matching_host(entry, host, port)
                && bool::from(entry.key_blob.as_slice().ct_eq(ca_key_blob))
        });
        if !ca_trusted {
            return Err(EgressError::SshProtocol(
                "SSH host certificate CA is not trusted in known_hosts".into(),
            ));
        }
        verify_ssh_signature(ca_key_blob, &cert_blob[..signed_len], sig_blob)?;
        Ok(inner_key_blob)
    }
}

fn parse_host_patterns(field: &str) -> Result<Vec<HostPattern>, EgressError> {
    let mut out = Vec::new();
    for item in field.split(',') {
        let token = item.trim();
        if token.is_empty() || token.contains(['*', '?', '!']) {
            return Err(EgressError::InvalidPolicy(
                "wildcards and negations are not allowed in pinned known_hosts".into(),
            ));
        }
        if let Some(rest) = token.strip_prefix("|1|") {
            let Some((salt_b64, hash_b64)) = rest.split_once('|') else {
                return Err(EgressError::InvalidPolicy(
                    "malformed hashed known_hosts entry".into(),
                ));
            };
            let salt = STANDARD.decode(salt_b64.as_bytes()).map_err(|_| {
                EgressError::InvalidPolicy("invalid hashed known_hosts salt".into())
            })?;
            let digest = STANDARD.decode(hash_b64.as_bytes()).map_err(|_| {
                EgressError::InvalidPolicy("invalid hashed known_hosts digest".into())
            })?;
            out.push(HostPattern::Hashed { salt, digest });
        } else {
            out.push(HostPattern::Exact(token.to_ascii_lowercase()));
        }
    }
    if out.is_empty() {
        return Err(EgressError::InvalidPolicy(
            "empty host pattern in known_hosts".into(),
        ));
    }
    Ok(out)
}

fn is_entry_matching_host(entry: &KnownHostEntry, host: &str, port: u16) -> bool {
    let candidate = if port == 22 {
        host.to_ascii_lowercase()
    } else {
        format!("[{}]:{port}", host.to_ascii_lowercase())
    };
    entry.patterns.iter().any(|pat| match pat {
        HostPattern::Exact(exact) => *exact == candidate,
        HostPattern::Hashed { salt, digest } => {
            let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, salt);
            let tag = hmac::sign(&key, candidate.as_bytes());
            bool::from(tag.as_ref().ct_eq(digest.as_slice()))
        }
    })
}

fn is_host_in_principals(raw: &[u8], host: &str) -> Result<bool, EgressError> {
    let mut r = SshReader::new(raw);
    while !r.is_empty() {
        if r.read_str()?.eq_ignore_ascii_case(host) {
            return Ok(true);
        }
    }
    Ok(false)
}
