use crate::CertificateAuthority;
use orch_runtime::RuntimeError;
use std::path::{Path, PathBuf};

pub(super) struct TrustFile {
    pub(super) host_file: PathBuf,
    pub(super) file_name: String,
    trust_pem: String,
}

impl TrustFile {
    pub(super) fn new(host_file: &Path, ca: &CertificateAuthority) -> Result<Self, RuntimeError> {
        Self::from_pem(host_file, ca.trust_pem())
    }

    /// Creates a `TrustFile` from public CA PEM only (used by both Tier 1 and Tier 2 placement).
    pub(super) fn from_pem(host_file: &Path, trust_pem: String) -> Result<Self, RuntimeError> {
        if !host_file.is_absolute() {
            return Err(RuntimeError::invalid(
                "proxy_trust",
                "requires absolute certificate path",
            ));
        }
        let file_name = host_file
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| RuntimeError::invalid("proxy_trust", "requires UTF-8 filename"))?
            .to_owned();
        Ok(Self {
            host_file: host_file.to_owned(),
            file_name,
            trust_pem,
        })
    }

    pub(super) fn trust_pem(&self) -> &str {
        &self.trust_pem
    }

    pub(super) fn ensure_valid_under(&self, host_home: &Path) -> Result<(), RuntimeError> {
        let metadata = std::fs::symlink_metadata(&self.host_file)
            .map_err(|error| RuntimeError::io("inspect proxy trust", error))?;
        let actual = std::fs::canonicalize(&self.host_file)
            .map_err(|error| RuntimeError::io("resolve proxy trust", error))?;
        if !metadata.is_file()
            || !actual.starts_with(host_home)
            || metadata.len() > 65_536
            || !metadata.permissions().readonly()
        {
            return Err(RuntimeError::invalid(
                "proxy_trust",
                "requires a read-only public certificate inside session home",
            ));
        }
        let content =
            std::fs::read(&actual).map_err(|error| RuntimeError::io("read proxy trust", error))?;
        if content != self.trust_pem.as_bytes() {
            return Err(RuntimeError::invalid(
                "proxy_trust",
                "certificate does not match session CA",
            ));
        }
        Ok(())
    }
}
