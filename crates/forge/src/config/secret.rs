use crate::Error;
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

#[derive(Clone)]
pub(crate) enum SecretSource {
    File(PathBuf),
    Inline(Zeroizing<String>),
}

pub(super) fn resolve_secret(source: Option<&SecretSource>) -> Result<Zeroizing<String>, Error> {
    match source.ok_or(Error::Denied)? {
        SecretSource::Inline(token) => Ok(token.clone()),
        SecretSource::File(path) => read_secret_file(path),
    }
}

fn read_secret_file(path: &Path) -> Result<Zeroizing<String>, Error> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|_| Error::Unavailable)?;
    if !file.metadata().map_err(|_| Error::Unavailable)?.is_file() {
        return Err(Error::Configuration);
    }
    let mut bytes = Zeroizing::new(String::new());
    file.take(65_537)
        .read_to_string(&mut bytes)
        .map_err(|_| Error::Unavailable)?;
    let len = bytes.trim_end_matches(['\r', '\n']).len();
    bytes.truncate(len);
    if bytes.is_empty() || bytes.len() > 65_536 || bytes.chars().any(char::is_control) {
        return Err(Error::Configuration);
    }
    Ok(bytes)
}

pub fn static_connection_id(
    actor: gatehouse_wire::ActorId,
    profile: gatehouse_wire::ProfileId,
    repository: &str,
) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(actor.to_string().as_bytes());
    hasher.update(b"\0");
    hasher.update(profile.to_string().as_bytes());
    hasher.update(b"\0");
    hasher.update(repository.as_bytes());
    let digest = hex::encode(hasher.finalize());
    format!("static-{}", &digest[..16])
}

pub(crate) fn is_https(url: &url::Url) -> bool {
    url.scheme() == "https"
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && url.path() != "/"
}
