//! Pure-Rust fingerprint previews for `known_hosts` and PEM CA certificates.

pub use super::crypto_sha256::sha256_bytes;

/// Parsed `known_hosts` line with its OpenSSH `SHA256:<base64>` fingerprint preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownHostFingerprint {
    pub hosts: String,
    pub key_type: String,
    pub fingerprint: String,
    pub is_cert_authority: bool,
    pub error: Option<String>,
}

/// Computes OpenSSH `SHA256:...` fingerprints for every non-comment line in `known_hosts`.
pub fn known_hosts_fingerprints(raw: &str) -> Vec<KnownHostFingerprint> {
    let mut results = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(first) = parts.next() else {
            continue;
        };
        let (is_ca, hosts) = if first == "@cert-authority" {
            let Some(host_col) = parts.next() else {
                results.push(KnownHostFingerprint {
                    hosts: "@cert-authority".into(),
                    key_type: String::new(),
                    fingerprint: String::new(),
                    is_cert_authority: true,
                    error: Some("Missing host pattern after @cert-authority.".into()),
                });
                continue;
            };
            (true, host_col)
        } else {
            (false, first)
        };
        let (Some(key_type), Some(blob)) = (parts.next(), parts.next()) else {
            results.push(KnownHostFingerprint {
                hosts: hosts.to_owned(),
                key_type: String::new(),
                fingerprint: String::new(),
                is_cert_authority: is_ca,
                error: Some("Expected '<host> <key-type> <base64-key>'.".into()),
            });
            continue;
        };
        match base64_decode(blob) {
            Some(decoded) if !decoded.is_empty() => {
                let digest = sha256_bytes(&decoded);
                results.push(KnownHostFingerprint {
                    hosts: hosts.to_owned(),
                    key_type: key_type.to_owned(),
                    fingerprint: format!("SHA256:{}", base64_encode_nopad(&digest)),
                    is_cert_authority: is_ca,
                    error: None,
                });
            }
            _ => results.push(KnownHostFingerprint {
                hosts: hosts.to_owned(),
                key_type: key_type.to_owned(),
                fingerprint: String::new(),
                is_cert_authority: is_ca,
                error: Some("Invalid Base64 public key blob.".into()),
            }),
        }
    }
    results
}

/// Computes colon-separated hex SHA-256 fingerprints for each PEM certificate block.
pub fn pem_ca_fingerprints(pem: &str) -> Vec<String> {
    let mut fingerprints = Vec::new();
    let mut in_cert = false;
    let mut body = String::new();
    for raw in pem.lines() {
        let line = raw.trim();
        if line == "-----BEGIN CERTIFICATE-----" {
            in_cert = true;
            body.clear();
        } else if line == "-----END CERTIFICATE-----" && in_cert {
            in_cert = false;
            if let Some(der) = base64_decode(&body)
                && !der.is_empty()
            {
                let digest = sha256_bytes(&der);
                let hex = digest
                    .iter()
                    .map(|byte| format!("{byte:02X}"))
                    .collect::<Vec<_>>()
                    .join(":");
                fingerprints.push(hex);
            }
            body.clear();
        } else if in_cert {
            body.push_str(line);
        }
    }
    fingerprints
}

fn base64_decode(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity((input.len() * 3) / 4);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;
    for byte in input.bytes() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        if byte == b'=' {
            break;
        }
        let val = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    Some(out)
}

fn base64_encode_nopad(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((bytes.len() * 4).div_ceil(3));
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
        let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3f) as usize] as char);
        }
    }
    out
}
