use crate::{ApiError, Client};
use gatehouse_cli::ApiArgs;
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
};
use zeroize::{Zeroize, Zeroizing};

#[derive(Serialize, Deserialize)]
struct StoredSession {
    origin: String,
    token: String,
}
impl Drop for StoredSession {
    fn drop(&mut self) {
        self.token.zeroize();
    }
}

pub(crate) fn path(args: &ApiArgs) -> Result<PathBuf, ApiError> {
    if let Some(path) = &args.session_file {
        return Ok(path.clone());
    }
    let directory = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .ok_or(ApiError::Invalid("set --session-file or XDG_CONFIG_HOME"))?;
    Ok(directory.join("gatehouse/session.json"))
}
pub(crate) fn read_file(
    path: &Path,
    limit: u64,
    private: bool,
) -> Result<Zeroizing<String>, ApiError> {
    #[cfg(unix)]
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(ApiError::Invalid("input must be a bounded regular file"));
    }
    #[cfg(unix)]
    if private
        && (metadata.mode() & 0o077 != 0
            || metadata.nlink() != 1
            || metadata.uid() != nix::unistd::geteuid().as_raw())
    {
        return Err(ApiError::Invalid(
            "CLI session and token files must be private, owned by this user, and have one link",
        ));
    }
    let mut value = Zeroizing::new(String::new());
    file.take(limit + 1).read_to_string(&mut value)?;
    if value.len() as u64 > limit {
        return Err(ApiError::Invalid("input file exceeds size limit"));
    }
    Ok(value)
}
pub(crate) fn load(args: &ApiArgs, client: &mut Client) -> Result<(), ApiError> {
    if let Some(path) = &args.token_file {
        let text = read_file(path, 1024, true)?;
        return client.authenticate(Zeroizing::new(text.trim().to_owned()));
    }
    let text = read_file(&path(args)?, 4096, true)?;
    let session: StoredSession = serde_json::from_str(&text)
        .map_err(|_| ApiError::Invalid("invalid saved API session; run login"))?;
    if session.origin != client.origin() {
        return Err(ApiError::Invalid(
            "saved session belongs to another API URL; use a separate session file",
        ));
    }
    client.authenticate(Zeroizing::new(session.token.clone()))
}
pub(crate) fn save(args: &ApiArgs, client: &Client, token: String) -> Result<(), ApiError> {
    #[cfg(unix)]
    use std::os::unix::fs::DirBuilderExt;
    let path = path(args)?;
    let parent = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    builder.mode(0o700);
    builder.create(parent)?;
    let session = StoredSession {
        origin: client.origin(),
        token,
    };
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(&Zeroizing::new(serde_json::to_vec(&session)?))?;
    file.as_file().sync_all()?;
    file.persist(&path)
        .map_err(|error| ApiError::Io(error.error))?;
    std::fs::File::open(parent)?.sync_all()?;
    Ok(())
}
