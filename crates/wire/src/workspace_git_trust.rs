use crate::{ValidationErrors, validation::ValidationBuilder};
use base64::Engine;

pub const MAX_GIT_TRUST_BYTES: usize = 65_536;
pub const MAX_CA_CERTIFICATES: usize = 16;
pub const MAX_SSH_KNOWN_HOSTS_LINES: usize = 256;

const ALLOWED_SSH_KEY_TYPES: &[&str] = &[
    "ssh-ed25519",
    "ssh-rsa",
    "ecdsa-sha2-nistp256",
    "ecdsa-sha2-nistp384",
    "ecdsa-sha2-nistp521",
    "sk-ssh-ed25519@openssh.com",
    "sk-ecdsa-sha2-nistp256@openssh.com",
];

pub(crate) fn is_ssh_username(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && !value.starts_with(['-', '.'])
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

/// Validates a bounded bundle of 1..=16 public PEM X.509 certificates.
pub fn ensure_ca_pem(value: &str) -> Result<(), ValidationErrors> {
    let mut v = ValidationBuilder::default();
    v.require(
        is_valid_ca_pem(value),
        "ca_pem",
        "invalid",
        "requires 1 to 16 complete public PEM certificates within 64 KiB",
    );
    v.finish()
}

/// Validates bounded OpenSSH `known_hosts` lines without wildcards or option markers.
pub fn ensure_ssh_known_hosts(value: &str) -> Result<(), ValidationErrors> {
    let mut v = ValidationBuilder::default();
    v.require(
        is_valid_ssh_known_hosts(value),
        "ssh_known_hosts",
        "invalid",
        "requires 1 to 256 pinned OpenSSH known_hosts entries within 64 KiB",
    );
    v.finish()
}

fn is_valid_ca_pem(value: &str) -> bool {
    if value.is_empty() || value.len() > MAX_GIT_TRUST_BYTES || value.contains('\0') {
        return false;
    }
    let mut inside = false;
    let mut count = 0usize;
    let mut payload = String::new();
    for line in value
        .lines()
        .map(str::trim_ascii)
        .filter(|line| !line.is_empty())
    {
        match (inside, line) {
            (false, "-----BEGIN CERTIFICATE-----") => {
                inside = true;
                payload.clear();
            }
            (true, "-----END CERTIFICATE-----") => {
                inside = false;
                count += 1;
                if count > MAX_CA_CERTIFICATES || !is_der_sequence(&payload) {
                    return false;
                }
            }
            (true, part)
                if part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b)) =>
            {
                payload.push_str(part);
            }
            _ => return false,
        }
    }
    !inside && count > 0
}

fn is_der_sequence(base64_body: &str) -> bool {
    let Ok(der) = base64::engine::general_purpose::STANDARD.decode(base64_body) else {
        return false;
    };
    if der.len() < 4 || der[0] != 0x30 {
        return false;
    }
    let first = der[1];
    let (header_len, content_len) = if first < 0x80 {
        (2usize, usize::from(first))
    } else {
        let count = usize::from(first & 0x7f);
        if count == 0 || count > 3 || der.len() < 2 + count {
            return false;
        }
        let mut length = 0usize;
        for &byte in &der[2..2 + count] {
            length = (length << 8) | usize::from(byte);
        }
        (2 + count, length)
    };
    content_len > 0 && header_len.checked_add(content_len) == Some(der.len())
}

fn is_valid_ssh_known_hosts(value: &str) -> bool {
    if value.is_empty()
        || value.len() > MAX_GIT_TRUST_BYTES
        || value
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return false;
    }
    let mut count = 0usize;
    for raw_line in value.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        count += 1;
        if count > MAX_SSH_KNOWN_HOSTS_LINES {
            return false;
        }
        let mut parts = line.split_whitespace();
        let (Some(hosts), Some(key_type), Some(key_blob)) =
            (parts.next(), parts.next(), parts.next())
        else {
            return false;
        };
        if !ALLOWED_SSH_KEY_TYPES.contains(&key_type)
            || !is_valid_host_list(hosts)
            || !is_valid_ssh_key_blob(key_blob)
        {
            return false;
        }
    }
    count > 0
}

fn is_valid_host_list(hosts: &str) -> bool {
    if hosts.is_empty() || hosts.len() > 1024 || hosts.starts_with(['@', '-']) {
        return false;
    }
    hosts.split(',').all(is_valid_host_pattern)
}

fn is_valid_host_pattern(token: &str) -> bool {
    if token.is_empty()
        || token.len() > 255
        || token.starts_with(['-', '@', '!', '*'])
        || token.contains(['*', '?', '!', '/', '\\'])
    {
        return false;
    }
    if let Some(hashed) = token.strip_prefix("|1|") {
        let mut parts = hashed.split('|');
        let (Some(salt), Some(digest), None) = (parts.next(), parts.next(), parts.next()) else {
            return false;
        };
        return is_nonempty_base64(salt) && is_nonempty_base64(digest);
    }
    if let Some(rest) = token.strip_prefix('[') {
        let Some((host, port)) = rest.split_once("]:") else {
            return false;
        };
        let Ok(port) = port.parse::<u16>() else {
            return false;
        };
        return port > 0 && is_plain_host(host);
    }
    is_plain_host(token)
}

fn is_plain_host(host: &str) -> bool {
    !host.is_empty()
        && !host.starts_with('-')
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".:-".contains(&b))
}

fn is_nonempty_base64(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && base64::engine::general_purpose::STANDARD
            .decode(value)
            .is_ok_and(|bytes| !bytes.is_empty())
}

fn is_valid_ssh_key_blob(value: &str) -> bool {
    (16..=16_384).contains(&value.len())
        && base64::engine::general_purpose::STANDARD
            .decode(value)
            .is_ok_and(|bytes| bytes.len() >= 16)
}
