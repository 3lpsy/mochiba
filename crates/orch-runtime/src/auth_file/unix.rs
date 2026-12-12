#![allow(unsafe_code)]
use crate::{HarnessAuthFile, LaunchSpec, RuntimeError, RuntimeIdentity, SecretString};
use gatehouse_wire::HarnessKind;
use sha2::{Digest, Sha256};
use std::{
    ffi::CStr,
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::Path,
};
use zeroize::Zeroize;

const MAX_AUTH_FILE_BYTES: usize = 65_536;

pub(super) fn prepare(spec: &LaunchSpec) -> Result<(), RuntimeError> {
    let home = if spec.container_image.is_some() || !spec.mounts.is_empty() {
        &spec
            .mounts
            .iter()
            .find(|mount| mount.target == spec.home_directory && !mount.is_read_only)
            .ok_or(RuntimeError::Unsupported(
                "native auth requires a writable session-home mount",
            ))?
            .source
    } else {
        &spec.home_directory
    };
    let (uid, gid) = match spec.identity {
        RuntimeIdentity::Current => unsafe { (libc::geteuid(), libc::getegid()) },
        RuntimeIdentity::Unix { uid, gid, .. } => (uid, gid),
    };
    let root = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(home)
        .map_err(|e| RuntimeError::io("open private auth home", e))?;
    ensure_directory(&root, uid)?;
    for auth in &spec.auth_files {
        let (directory, filename) = auth_file_location(auth.harness)?;
        // All paths below are fixed names resolved beneath open directory descriptors.
        let created = unsafe { libc::mkdirat(root.as_raw_fd(), directory.as_ptr(), 0o700) } == 0;
        if !created && std::io::Error::last_os_error().kind() != std::io::ErrorKind::AlreadyExists {
            return Err(RuntimeError::io(
                "create native auth directory",
                std::io::Error::last_os_error(),
            ));
        }
        let directory = openat(&root, directory, libc::O_RDONLY | libc::O_DIRECTORY, 0)?;
        if created {
            ensure_owner(&directory, uid, gid)?;
        }
        ensure_directory(&directory, uid)?;
        let mut file = openat(
            &directory,
            filename,
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
            0o600,
        )?;
        ensure_owner(&file, uid, gid)?;
        file.write_all(auth.content.expose_secret().as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|e| RuntimeError::io("write native auth snapshot", e))?;
    }
    Ok(())
}

pub(super) fn read_refreshed(
    home: &Path,
    identity: &RuntimeIdentity,
    harness: HarnessKind,
    initial_digest: &[u8; 32],
) -> Result<Option<HarnessAuthFile>, RuntimeError> {
    let (directory, filename) = auth_file_location(harness)?;
    let (uid, _) = match identity {
        RuntimeIdentity::Current => unsafe { (libc::geteuid(), libc::getegid()) },
        RuntimeIdentity::Unix { uid, gid, .. } => (*uid, *gid),
    };
    let root = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(home)
        .map_err(|e| RuntimeError::io("open private auth home", e))?;
    ensure_directory(&root, uid)?;
    let dir = openat(&root, directory, libc::O_RDONLY | libc::O_DIRECTORY, 0)?;
    ensure_directory(&dir, uid)?;
    let file = openat(&dir, filename, libc::O_RDONLY | libc::O_NONBLOCK, 0)?;
    let metadata = file
        .metadata()
        .map_err(|e| RuntimeError::io("inspect native auth file", e))?;
    if !metadata.is_file() || metadata.uid() != uid || metadata.nlink() != 1 {
        return Err(RuntimeError::invalid(
            "auth_file",
            "must be a regular single-link file owned by the session identity",
        ));
    }
    if metadata.len() > MAX_AUTH_FILE_BYTES as u64 {
        return Err(RuntimeError::invalid(
            "auth_file",
            "native auth file exceeds size limit",
        ));
    }
    let mut bytes = Vec::new();
    let read_result = file
        .take((MAX_AUTH_FILE_BYTES + 1) as u64)
        .read_to_end(&mut bytes);
    if let Err(error) = read_result {
        bytes.zeroize();
        return Err(RuntimeError::io("read native auth file", error));
    }
    if bytes.is_empty() || bytes.len() > MAX_AUTH_FILE_BYTES || bytes.contains(&0) {
        bytes.zeroize();
        return Err(RuntimeError::invalid(
            "auth_file",
            "native auth file has invalid length or NUL bytes",
        ));
    }
    let digest: [u8; 32] = Sha256::digest(&bytes).into();
    if &digest == initial_digest {
        bytes.zeroize();
        return Ok(None);
    }
    let text = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => {
            let mut raw = error.into_bytes();
            raw.zeroize();
            return Err(RuntimeError::invalid(
                "auth_file",
                "native auth file must be valid UTF-8",
            ));
        }
    };
    let auth = HarnessAuthFile {
        harness,
        content: SecretString::new(text),
    };
    auth.ensure_valid()?;
    Ok(Some(auth))
}

fn auth_file_location(
    harness: HarnessKind,
) -> Result<(&'static CStr, &'static CStr), RuntimeError> {
    match harness {
        HarnessKind::Claude => Ok((c".claude", c".credentials.json")),
        HarnessKind::Codex => Ok((c".codex", c"auth.json")),
        HarnessKind::OpenCode | HarnessKind::Antigravity | HarnessKind::Acp => Err(
            RuntimeError::Unsupported("native auth snapshots for this harness"),
        ),
    }
}

fn openat(
    parent: &File,
    name: &CStr,
    flags: i32,
    mode: libc::mode_t,
) -> Result<File, RuntimeError> {
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            mode,
        )
    };
    if fd < 0 {
        return Err(RuntimeError::io(
            "open native auth file",
            std::io::Error::last_os_error(),
        ));
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn ensure_directory(file: &File, uid: u32) -> Result<(), RuntimeError> {
    let metadata = file
        .metadata()
        .map_err(|e| RuntimeError::io("inspect native auth directory", e))?;
    if !metadata.is_dir() || metadata.mode() & 0o077 != 0 || metadata.uid() != uid {
        return Err(RuntimeError::invalid(
            "auth_home",
            "must be a private directory owned by the session identity",
        ));
    }
    Ok(())
}

fn ensure_owner(file: &File, uid: u32, gid: u32) -> Result<(), RuntimeError> {
    let metadata = file
        .metadata()
        .map_err(|e| RuntimeError::io("inspect native auth ownership", e))?;
    if (metadata.uid() != uid || metadata.gid() != gid)
        && unsafe { libc::fchown(file.as_raw_fd(), uid, gid) } != 0
    {
        return Err(RuntimeError::io(
            "set native auth ownership",
            std::io::Error::last_os_error(),
        ));
    }
    Ok(())
}
