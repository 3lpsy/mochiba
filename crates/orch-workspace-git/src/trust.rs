use crate::GitError;
use std::{fs::OpenOptions, io::Read, path::Path};

/// Reads and validates a bounded public PEM CA bundle without leaking its path or contents.
pub fn read_ca_pem_file(path: &Path) -> Result<Vec<u8>, GitError> {
    let text = read_bounded_utf8(path, "CA certificate file")?;
    gatehouse_wire::ensure_ca_pem(&text).map_err(|_| GitError::Invalid("CA certificate"))?;
    Ok(text.into_bytes())
}

/// Reads and validates a bounded OpenSSH `known_hosts` file without leaking its path or contents.
pub fn read_ssh_known_hosts_file(path: &Path) -> Result<String, GitError> {
    let text = read_bounded_utf8(path, "SSH known_hosts file")?;
    gatehouse_wire::ensure_ssh_known_hosts(&text)
        .map_err(|_| GitError::Invalid("SSH host keys must be pinned"))?;
    Ok(text)
}

fn read_bounded_utf8(path: &Path, label: &'static str) -> Result<String, GitError> {
    let max = gatehouse_wire::MAX_GIT_TRUST_BYTES as u64;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Avoid blocking startup if the configured path points at a FIFO.
        options.custom_flags(nix::libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(|_| GitError::Invalid(label))?;
    let metadata = file.metadata().map_err(|_| GitError::Invalid(label))?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > max {
        return Err(GitError::Invalid(label));
    }
    let mut bytes = Vec::new();
    file.take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| GitError::Invalid(label))?;
    if u64::try_from(bytes.len()) != Ok(metadata.len()) {
        return Err(GitError::Invalid(label));
    }
    String::from_utf8(bytes).map_err(|_| GitError::Invalid(label))
}
