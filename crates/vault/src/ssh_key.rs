use crate::{CredentialMetadata, VaultError};
use gatehouse_wire::{CredentialPurpose, GitCredentialValue};
use zeroize::Zeroizing;

const RSA_UNSUPPORTED_MSG: &str =
    "Git SSH proxy supports Ed25519 and ECDSA P-256 keys; RSA client keys are not supported";
const UNSUPPORTED_KEY_MSG: &str =
    "Git SSH proxy requires an unencrypted Ed25519 or ECDSA P-256 OpenSSH private key";

/// Validates that a `GitSshProxy` credential holds an unencrypted Ed25519 or ECDSA P-256 key.
pub(crate) fn ensure_git_ssh_proxy_value(
    metadata: &CredentialMetadata,
    value: &str,
) -> Result<(), VaultError> {
    if !metadata
        .allowed_deliveries
        .iter()
        .any(|d| d.purpose == CredentialPurpose::GitSshProxy)
    {
        return Ok(());
    }
    let pem = extract_private_key_pem(metadata, value)?;
    parse_openssh_key_type(&pem)?;
    Ok(())
}

/// Extracts the OpenSSH `authorized_keys`-format public key line without returning private bytes.
pub(crate) fn extract_public_key_line(
    metadata: &CredentialMetadata,
    value: &str,
) -> Result<String, VaultError> {
    let pem = extract_private_key_pem(metadata, value)?;
    let (key_type, pub_blob) = parse_openssh_key_type(&pem)?;
    Ok(format!("{key_type} {}", encode_base64(&pub_blob)))
}

fn extract_private_key_pem(
    metadata: &CredentialMetadata,
    value: &str,
) -> Result<Zeroizing<String>, VaultError> {
    if metadata.git.is_some() {
        let payload: GitCredentialValue = serde_json::from_str(value)
            .map_err(|_| VaultError::Invalid("invalid Git credential JSON"))?;
        return match payload {
            GitCredentialValue::SshKey { private_key, .. } => Ok(Zeroizing::new(private_key)),
            GitCredentialValue::HttpsToken { .. } => {
                Err(VaultError::Invalid("Git SSH proxy requires an SSH key"))
            }
        };
    }
    if value.trim_start().starts_with('{')
        && let Ok(GitCredentialValue::SshKey { private_key, .. }) =
            serde_json::from_str::<GitCredentialValue>(value)
    {
        return Ok(Zeroizing::new(private_key));
    }
    Ok(Zeroizing::new(value.to_owned()))
}

fn parse_openssh_key_type(pem: &str) -> Result<(String, Vec<u8>), VaultError> {
    const MAGIC: &[u8] = b"openssh-key-v1\0";
    if pem.contains("BEGIN RSA PRIVATE KEY") {
        return Err(VaultError::Invalid(RSA_UNSUPPORTED_MSG));
    }
    let body = extract_openssh_pem_body(pem).ok_or(VaultError::Invalid(UNSUPPORTED_KEY_MSG))?;
    let raw = Zeroizing::new(
        decode_base64(&body).map_err(|()| VaultError::Invalid(UNSUPPORTED_KEY_MSG))?,
    );
    if !raw.starts_with(MAGIC) {
        return Err(VaultError::Invalid(UNSUPPORTED_KEY_MSG));
    }
    let mut cursor = &raw[MAGIC.len()..];
    let cipher = read_ssh_bytes(&mut cursor)?;
    let kdf = read_ssh_bytes(&mut cursor)?;
    let _kdf_options = read_ssh_bytes(&mut cursor)?;
    if cipher != b"none" || kdf != b"none" {
        return Err(VaultError::Invalid(
            "Git SSH proxy requires an unencrypted OpenSSH private key",
        ));
    }
    let key_count = read_u32(&mut cursor)?;
    if key_count != 1 {
        return Err(VaultError::Invalid(UNSUPPORTED_KEY_MSG));
    }
    let pub_blob = read_ssh_bytes(&mut cursor)?;
    let mut pub_cursor = pub_blob;
    let algo = read_ssh_bytes(&mut pub_cursor)?;
    match algo {
        b"ssh-ed25519" => Ok(("ssh-ed25519".to_owned(), pub_blob.to_vec())),
        b"ecdsa-sha2-nistp256" => Ok(("ecdsa-sha2-nistp256".to_owned(), pub_blob.to_vec())),
        b"ssh-rsa" | b"rsa-sha2-256" | b"rsa-sha2-512" => {
            Err(VaultError::Invalid(RSA_UNSUPPORTED_MSG))
        }
        _ => Err(VaultError::Invalid(UNSUPPORTED_KEY_MSG)),
    }
}

fn extract_openssh_pem_body(pem: &str) -> Option<Zeroizing<String>> {
    let mut lines = pem.lines();
    let mut in_body = false;
    let mut body = Zeroizing::new(String::new());
    for line in &mut lines {
        let trimmed = line.trim();
        if trimmed == concat!("-----BEGIN ", "OPENSSH PRIVATE KEY-----") {
            in_body = true;
            continue;
        }
        if trimmed == "-----END OPENSSH PRIVATE KEY-----" {
            return if in_body && !body.is_empty() {
                Some(body)
            } else {
                None
            };
        }
        if in_body {
            body.push_str(trimmed);
        }
    }
    None
}

fn read_u32(cursor: &mut &[u8]) -> Result<u32, VaultError> {
    if cursor.len() < 4 {
        return Err(VaultError::Invalid(UNSUPPORTED_KEY_MSG));
    }
    let (head, tail) = cursor.split_at(4);
    *cursor = tail;
    Ok(u32::from_be_bytes([head[0], head[1], head[2], head[3]]))
}

fn read_ssh_bytes<'a>(cursor: &mut &'a [u8]) -> Result<&'a [u8], VaultError> {
    let len =
        usize::try_from(read_u32(cursor)?).map_err(|_| VaultError::Invalid(UNSUPPORTED_KEY_MSG))?;
    if cursor.len() < len {
        return Err(VaultError::Invalid(UNSUPPORTED_KEY_MSG));
    }
    let (head, tail) = cursor.split_at(len);
    *cursor = tail;
    Ok(head)
}

fn decode_base64(input: &str) -> Result<Vec<u8>, ()> {
    let bytes: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if bytes.is_empty() || !bytes.len().is_multiple_of(4) {
        return Err(());
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.as_chunks::<4>().0 {
        let mut vals = [0_u8; 4];
        let mut pad = 0_usize;
        for (idx, &b) in chunk.iter().enumerate() {
            if b == b'=' {
                if idx < 2 || (idx == 2 && chunk[3] != b'=') {
                    return Err(());
                }
                pad += 1;
                vals[idx] = 0;
            } else {
                vals[idx] = b64_val(b).ok_or(())?;
            }
        }
        out.push((vals[0] << 2) | (vals[1] >> 4));
        if pad < 2 {
            out.push((vals[1] << 4) | (vals[2] >> 2));
        }
        if pad == 0 {
            out.push((vals[2] << 6) | vals[3]);
        }
    }
    Ok(out)
}

fn b64_val(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        out.push(TABLE[usize::from(b0 >> 2)] as char);
        out.push(TABLE[usize::from(((b0 & 0x03) << 4) | (b1 >> 4))] as char);
        out.push(if chunk.len() > 1 {
            TABLE[usize::from(((b1 & 0x0f) << 2) | (b2 >> 6))] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[usize::from(b2 & 0x3f)] as char
        } else {
            '='
        });
    }
    out
}
