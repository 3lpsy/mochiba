use crate::web_push::WebPushError;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use gatehouse_wire::PUSH_P256DH_BYTES;
use mochiba_private_files::{FileCheck, FileKind, FileRefusal, ensure_private};
use ring::{
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair},
};
use serde_json::json;
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::Path,
};
use url::Url;
use zeroize::Zeroizing;

const MAX_VAPID_KEY_FILE_BYTES: u64 = 512;
const MAX_VAPID_SUBJECT_LEN: usize = 256;

/// P-256 VAPID signing identity persisted as a `0600` PKCS#8 DER file.
pub struct VapidKeyPair {
    key_pair: EcdsaKeyPair,
    public_key_b64: String,
    subject: String,
    rng: SystemRandom,
}

impl VapidKeyPair {
    /// Load an existing private VAPID key file or atomically generate a new `0600` PKCS#8 keypair.
    pub fn load_or_create(path: &Path, subject: String) -> Result<Self, WebPushError> {
        validate_vapid_subject(&subject)?;
        let parent = path
            .parent()
            .filter(|_| path.is_absolute())
            .ok_or_else(|| FileRefusal::new(path, FileCheck::NotAbsolute))?;
        let parent_meta = std::fs::metadata(parent)
            .map_err(|error| FileRefusal::io(parent, "inspect", &error))?;
        ensure_private(parent, &parent_meta, FileKind::Directory)?;

        let rng = SystemRandom::new();
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW);
        }
        let file = match options.open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Self::create(path, parent, subject, rng);
            }
            Err(error) => return Err(FileRefusal::io(path, "open", &error).into()),
        };

        let meta = file
            .metadata()
            .map_err(|error| FileRefusal::io(path, "inspect", &error))?;
        ensure_private(path, &meta, FileKind::File)?;
        if meta.len() == 0 || meta.len() > MAX_VAPID_KEY_FILE_BYTES {
            return Err(FileRefusal::new(path, FileCheck::Size(meta.len())).into());
        }
        let mut bytes = Zeroizing::new(Vec::new());
        file.take(MAX_VAPID_KEY_FILE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| FileRefusal::io(path, "read", &error))?;
        if bytes.is_empty() || bytes.len() as u64 > MAX_VAPID_KEY_FILE_BYTES {
            return Err(FileRefusal::new(path, FileCheck::Size(bytes.len() as u64)).into());
        }
        Self::from_pkcs8(&bytes, subject, rng)
    }

    fn create(
        path: &Path,
        parent: &Path,
        subject: String,
        rng: SystemRandom,
    ) -> Result<Self, WebPushError> {
        let doc = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng)
            .map_err(|_| WebPushError::Crypto)?;
        let bytes = Zeroizing::new(doc.as_ref().to_vec());

        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let mut file = options
            .open(path)
            .map_err(|error| FileRefusal::io(path, "create", &error))?;
        file.write_all(&bytes)
            .map_err(|error| FileRefusal::io(path, "write", &error))?;
        file.sync_all()
            .map_err(|error| FileRefusal::io(path, "sync", &error))?;
        File::open(parent)
            .and_then(|dir| dir.sync_all())
            .map_err(|error| FileRefusal::io(parent, "sync", &error))?;

        Self::from_pkcs8(&bytes, subject, rng)
    }

    fn from_pkcs8(
        pkcs8_bytes: &[u8],
        subject: String,
        rng: SystemRandom,
    ) -> Result<Self, WebPushError> {
        let key_pair =
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8_bytes, &rng)
                .map_err(|_| WebPushError::InvalidKeyFile)?;
        let public = key_pair.public_key().as_ref();
        if public.len() != PUSH_P256DH_BYTES || public[0] != 0x04 {
            return Err(WebPushError::InvalidKeyFile);
        }
        let public_key_b64 = URL_SAFE_NO_PAD.encode(public);
        Ok(Self {
            key_pair,
            public_key_b64,
            subject,
            rng,
        })
    }

    pub fn public_key_b64(&self) -> &str {
        &self.public_key_b64
    }

    pub fn subject(&self) -> &str {
        &self.subject
    }

    /// Build an RFC 8292 `Authorization: vapid t=<ES256 JWT>, k=<pub>` header value.
    pub fn authorization_header(
        &self,
        audience: &str,
        now_secs: u64,
        ttl_secs: u64,
    ) -> Result<String, WebPushError> {
        let header = URL_SAFE_NO_PAD.encode(r#"{"typ":"JWT","alg":"ES256"}"#);
        let exp = now_secs.saturating_add(ttl_secs);
        let claims_json = serde_json::to_vec(&json!({
            "aud": audience,
            "exp": exp,
            "sub": self.subject,
        }))
        .map_err(|_| WebPushError::Crypto)?;
        let claims = URL_SAFE_NO_PAD.encode(claims_json);
        let signing_input = format!("{header}.{claims}");
        let signature = self
            .key_pair
            .sign(&self.rng, signing_input.as_bytes())
            .map_err(|_| WebPushError::Crypto)?;
        let sig_b64 = URL_SAFE_NO_PAD.encode(signature.as_ref());
        Ok(format!(
            "vapid t={signing_input}.{sig_b64}, k={}",
            self.public_key_b64
        ))
    }
}

/// Validate an RFC 8292 VAPID `sub` claim: `https://` URL or `mailto:local@host`.
pub fn validate_vapid_subject(subject: &str) -> Result<(), WebPushError> {
    if subject.is_empty()
        || subject.len() > MAX_VAPID_SUBJECT_LEN
        || subject
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return Err(WebPushError::InvalidSubject);
    }
    if let Some(addr) = subject.strip_prefix("mailto:") {
        let (local, host) = addr.split_once('@').ok_or(WebPushError::InvalidSubject)?;
        if local.is_empty()
            || host.is_empty()
            || host.contains('@')
            || !local.bytes().all(is_mailto_local_byte)
            || !is_valid_mailto_host(host)
        {
            return Err(WebPushError::InvalidSubject);
        }
        return Ok(());
    }
    let url = Url::parse(subject).map_err(|_| WebPushError::InvalidSubject)?;
    if url.scheme() != "https"
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err(WebPushError::InvalidSubject);
    }
    Ok(())
}

fn is_mailto_local_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b".!#$%&'*+-/=?^_`{|}~".contains(&byte)
}

fn is_valid_mailto_host(host: &str) -> bool {
    !host.starts_with('.')
        && !host.ends_with('.')
        && !host.contains("..")
        && host.split('.').all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}
