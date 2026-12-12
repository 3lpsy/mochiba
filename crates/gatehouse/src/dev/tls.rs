use super::config::Error;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Serialize, Deserialize)]
pub(super) struct TlsMaterial {
    pub(super) certificate: String,
    pub(super) key: String,
}

pub(super) fn certificate(directory: &Path, remote: bool) -> Result<TlsMaterial, Error> {
    use std::io::{Read, Write};
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let path = directory.join(if remote {
        "development-remote-tls.json"
    } else {
        "development-tls.json"
    });
    if path.exists() {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.mode() & 0o077 != 0 || metadata.nlink() != 1 {
            return Err("development TLS file must be private and regular".into());
        }
        let mut bytes = zeroize::Zeroizing::new(Vec::new());
        file.take(65537).read_to_end(&mut bytes)?;
        if bytes.len() > 65536 {
            return Err("development TLS file too large".into());
        }
        return Ok(serde_json::from_slice(&bytes)?);
    }
    let certificate =
        rcgen::generate_simple_self_signed(vec!["localhost".into(), "gatehouse".into()])?;
    let tls = TlsMaterial {
        certificate: certificate.cert.pem(),
        key: certificate.signing_key.serialize_pem(),
    };
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(&zeroize::Zeroizing::new(serde_json::to_vec(&tls)?))?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    std::fs::File::open(directory)?.sync_all()?;
    Ok(tls)
}

impl Drop for TlsMaterial {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.key.zeroize();
    }
}

impl TlsMaterial {
    pub(super) fn configuration(&self, client_ca: &str) -> tonic::transport::ServerTlsConfig {
        tonic::transport::ServerTlsConfig::new()
            .identity(tonic::transport::Identity::from_pem(
                &self.certificate,
                &self.key,
            ))
            .client_ca_root(tonic::transport::Certificate::from_pem(client_ca))
            .client_auth_optional(true)
    }
}
