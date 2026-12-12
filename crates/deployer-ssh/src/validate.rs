use std::{fs, net::IpAddr, path::Path};

use deployer::DeployError;
use mochiba_private_files::{FileKind, ensure_private};

use crate::SshDeployConfig;

const MAX_HOSTNAME_BYTES: usize = 253;
const MAX_LABEL_BYTES: usize = 63;
const MAX_USERNAME_BYTES: usize = 32;
const MAX_LOCAL_PATH_BYTES: usize = 4_096;
const MAX_REMOTE_PATH_BYTES: usize = 256;
const MAX_IDENTITY_FILE_BYTES: u64 = 65_536;
const MAX_KNOWN_HOSTS_BYTES: u64 = 1_048_576;
const MIN_CONNECT_TIMEOUT_SECS: u16 = 1;
const MAX_CONNECT_TIMEOUT_SECS: u16 = 120;

/// Validate every field and local file invariant on an `SshDeployConfig`.
pub(crate) fn validate_config(config: &SshDeployConfig) -> Result<(), DeployError> {
    if !is_valid_host(&config.host)
        || config.port == 0
        || !is_valid_username(&config.username)
        || !(MIN_CONNECT_TIMEOUT_SECS..=MAX_CONNECT_TIMEOUT_SECS)
            .contains(&config.connect_timeout_secs)
        || !is_valid_remote_path(&config.remote_base_dir, 2)
        || !is_valid_remote_path(&config.remote_gatehouse_bin, 1)
    {
        return Err(DeployError::Invalid);
    }
    if let Some(ssh_bin) = &config.ssh_bin
        && !is_clean_local_path(ssh_bin, false)
    {
        return Err(DeployError::Invalid);
    }
    ensure_identity_file(&config.identity_file)?;
    ensure_known_hosts_file(&config.known_hosts_file)?;
    Ok(())
}

pub(crate) fn is_valid_host(host: &str) -> bool {
    if host.is_empty() || host.contains('%') {
        return false;
    }
    if host.parse::<IpAddr>().is_ok() {
        return true;
    }
    if host.len() > MAX_HOSTNAME_BYTES
        || host.starts_with('.')
        || host.ends_with('.')
        || host.contains("..")
    {
        return false;
    }
    host.split('.').all(is_valid_dns_label)
}

fn is_valid_dns_label(label: &str) -> bool {
    let bytes = label.as_bytes();
    (1..=MAX_LABEL_BYTES).contains(&bytes.len())
        && bytes[0] != b'-'
        && bytes[bytes.len() - 1] != b'-'
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
}

pub(crate) fn is_valid_username(username: &str) -> bool {
    let bytes = username.as_bytes();
    if !(1..=MAX_USERNAME_BYTES).contains(&bytes.len()) {
        return false;
    }
    let first = bytes[0];
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return false;
    }
    bytes[1..]
        .iter()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(*byte, b'_' | b'.' | b'-'))
}

pub(crate) fn is_valid_remote_path(path: &Path, min_components: usize) -> bool {
    let Some(raw) = path.to_str() else {
        return false;
    };
    if !(2..=MAX_REMOTE_PATH_BYTES).contains(&raw.len())
        || !raw.starts_with('/')
        || raw.ends_with('/')
        || raw.contains("//")
    {
        return false;
    }
    if !raw
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'_' | b'.' | b'-'))
    {
        return false;
    }
    let mut count = 0usize;
    for segment in raw[1..].split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return false;
        }
        count += 1;
    }
    count >= min_components
}

fn is_clean_local_path(path: &Path, forbid_ssh_option_chars: bool) -> bool {
    let Some(raw) = path.to_str() else {
        return false;
    };
    if raw.len() < 2
        || raw.len() > MAX_LOCAL_PATH_BYTES
        || !path.is_absolute()
        || raw.ends_with('/')
        || raw.contains("//")
    {
        return false;
    }
    if raw.bytes().any(|byte| byte < 0x20 || byte == 0x7f) {
        return false;
    }
    if forbid_ssh_option_chars
        && raw
            .bytes()
            .any(|byte| byte.is_ascii_whitespace() || matches!(byte, b'\'' | b'"' | b'%' | b'='))
    {
        return false;
    }
    !raw.split('/')
        .any(|segment| segment == "." || segment == "..")
}

fn ensure_identity_file(path: &Path) -> Result<(), DeployError> {
    if !is_clean_local_path(path, true) {
        return Err(DeployError::Invalid);
    }
    let meta = fs::symlink_metadata(path).map_err(|_| DeployError::Invalid)?;
    if meta.file_type().is_symlink() {
        return Err(DeployError::Invalid);
    }
    ensure_private(path, &meta, FileKind::File).map_err(|_| DeployError::Invalid)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (meta.mode() & 0o7777) != 0o600 {
            return Err(DeployError::Invalid);
        }
    }
    if !(1..=MAX_IDENTITY_FILE_BYTES).contains(&meta.len()) {
        return Err(DeployError::Invalid);
    }
    Ok(())
}

fn ensure_known_hosts_file(path: &Path) -> Result<(), DeployError> {
    if !is_clean_local_path(path, true) {
        return Err(DeployError::Invalid);
    }
    let meta = fs::symlink_metadata(path).map_err(|_| DeployError::Invalid)?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(DeployError::Invalid);
    }
    if !(1..=MAX_KNOWN_HOSTS_BYTES).contains(&meta.len()) {
        return Err(DeployError::Invalid);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let euid = nix::unistd::geteuid().as_raw();
        let uid = meta.uid();
        if (uid != 0 && uid != euid) || (meta.mode() & 0o022) != 0 {
            return Err(DeployError::Invalid);
        }
    }
    Ok(())
}
