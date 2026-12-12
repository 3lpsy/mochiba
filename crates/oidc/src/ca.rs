use crate::OidcError;
use std::{fs::OpenOptions, io::Read, path::Path};

const MAX_CA_BYTES: u64 = 65_536;
const MAX_CA_CERTIFICATES: usize = 16;

/// Reads a bounded public PEM CA bundle without leaking its path or contents on failure.
pub(crate) fn public_roots(path: &Path) -> Result<Vec<reqwest::Certificate>, OidcError> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Avoid blocking startup if the configured path points at a FIFO.
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options
        .open(path)
        .map_err(|_| OidcError::Invalid("OIDC CA file could not be opened"))?;
    let metadata = file
        .metadata()
        .map_err(|_| OidcError::Invalid("OIDC CA file metadata could not be read"))?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > MAX_CA_BYTES {
        return Err(OidcError::Invalid(
            "OIDC CA file must be a regular public PEM file of 1..65536 bytes",
        ));
    }
    let mut bytes = Vec::new();
    file.take(MAX_CA_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| OidcError::Invalid("OIDC CA file could not be read"))?;
    if u64::try_from(bytes.len()) != Ok(metadata.len()) {
        return Err(OidcError::Invalid(
            "OIDC CA file changed or exceeded its bound",
        ));
    }
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| OidcError::Invalid("OIDC CA file must contain only public certificates"))?;
    let count = count_certificate_blocks(text)?;
    let roots = reqwest::Certificate::from_pem_bundle(&bytes)
        .map_err(|_| OidcError::Invalid("OIDC CA file contains an invalid certificate"))?;
    if roots.len() != count {
        return Err(OidcError::Invalid(
            "OIDC CA file certificate inventory differs",
        ));
    }
    Ok(roots)
}

fn count_certificate_blocks(text: &str) -> Result<usize, OidcError> {
    let mut inside = false;
    let mut count = 0;
    for line in text
        .lines()
        .map(str::trim_ascii)
        .filter(|line| !line.is_empty())
    {
        match (inside, line) {
            (false, "-----BEGIN CERTIFICATE-----") => inside = true,
            (true, "-----END CERTIFICATE-----") => {
                inside = false;
                count += 1;
                if count > MAX_CA_CERTIFICATES {
                    return Err(OidcError::Invalid("OIDC CA file exceeds 16 certificates"));
                }
            }
            (true, value)
                if value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"+/=".contains(&byte)) => {}
            _ => {
                return Err(OidcError::Invalid(
                    "OIDC CA file must contain only public certificates",
                ));
            }
        }
    }
    if inside || count == 0 {
        return Err(OidcError::Invalid(
            "OIDC CA file must contain complete public certificates",
        ));
    }
    Ok(count)
}
