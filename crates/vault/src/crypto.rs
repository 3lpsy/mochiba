use crate::VaultError;
use aes_gcm::{
    Aes256Gcm, KeyInit, Nonce,
    aead::{Aead, Payload},
};
use mochiba_private_files::{FileCheck, FileKind, FileRefusal, ensure_private};
use serde::{Deserialize, Serialize};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::Path,
};
use zeroize::Zeroizing;

pub(crate) struct MasterKey(Zeroizing<[u8; 32]>);

#[derive(Clone, Serialize, Deserialize)]
pub struct SealedEnvelope {
    version: u8,
    nonce: [u8; 12],
    key_nonce: [u8; 12],
    wrapped_key: Vec<u8>,
    ciphertext: Vec<u8>,
}

pub(crate) type Envelope = SealedEnvelope;

impl MasterKey {
    pub(crate) fn fingerprint(&self) -> String {
        use sha2::{Digest, Sha256};
        hex::encode(Sha256::digest(self.0.as_slice()))
    }

    pub(crate) fn open(path: &Path) -> Result<Self, VaultError> {
        let failed = |operation, error: &std::io::Error| FileRefusal::io(path, operation, error);
        let parent = path
            .parent()
            .filter(|_| path.is_absolute())
            .ok_or_else(|| FileRefusal::new(path, FileCheck::NotAbsolute))?;
        let parent_metadata = std::fs::metadata(parent)
            .map_err(|error| FileRefusal::io(parent, "inspect", &error))?;
        ensure_private(parent, &parent_metadata, FileKind::Directory)?;
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW);
        }
        let mut file = match options.open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Self::create(path, parent);
            }
            Err(error) => return Err(failed("open", &error).into()),
        };
        let metadata = file.metadata().map_err(|error| failed("inspect", &error))?;
        ensure_private(path, &metadata, FileKind::File)?;
        if metadata.len() != 32 {
            return Err(FileRefusal::new(path, FileCheck::Size(metadata.len())).into());
        }
        let mut key = Zeroizing::new([0; 32]);
        file.read_exact(&mut *key)
            .map_err(|error| failed("read", &error))?;
        Ok(Self(key))
    }

    fn create(path: &Path, parent: &Path) -> Result<Self, VaultError> {
        let failed = |operation, error: &std::io::Error| FileRefusal::io(path, operation, error);
        let key = random::<32>()?;
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let mut file = options
            .open(path)
            .map_err(|error| failed("create", &error))?;
        file.write_all(&*key)
            .map_err(|error| failed("write", &error))?;
        file.sync_all().map_err(|error| failed("sync", &error))?;
        File::open(parent)
            .and_then(|file| file.sync_all())
            .map_err(|error| FileRefusal::io(parent, "sync", &error))?;
        Ok(Self(key))
    }

    pub(crate) fn encrypt(&self, aad: &[u8], secret: &[u8]) -> Result<Envelope, VaultError> {
        let data_key = random::<32>()?;
        let nonce = *random::<12>()?;
        let key_nonce = *random::<12>()?;
        let data_cipher =
            Aes256Gcm::new_from_slice(&*data_key).map_err(|_| VaultError::Encryption)?;
        let key_cipher = Aes256Gcm::new_from_slice(&*self.0).map_err(|_| VaultError::Encryption)?;
        let ciphertext = data_cipher
            .encrypt(Nonce::from_slice(&nonce), Payload { msg: secret, aad })
            .map_err(|_| VaultError::Encryption)?;
        let wrapped_key = key_cipher
            .encrypt(
                Nonce::from_slice(&key_nonce),
                Payload {
                    msg: &*data_key,
                    aad,
                },
            )
            .map_err(|_| VaultError::Encryption)?;
        Ok(Envelope {
            version: 1,
            nonce,
            key_nonce,
            wrapped_key,
            ciphertext,
        })
    }

    pub(crate) fn decrypt(
        &self,
        aad: &[u8],
        encrypted: &Envelope,
    ) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        if encrypted.version != 1
            || encrypted.wrapped_key.len() != 48
            || encrypted.ciphertext.len() > 65_552
        {
            return Err(VaultError::Encryption);
        }
        let key_cipher = Aes256Gcm::new_from_slice(&*self.0).map_err(|_| VaultError::Encryption)?;
        let data_key = Zeroizing::new(
            key_cipher
                .decrypt(
                    Nonce::from_slice(&encrypted.key_nonce),
                    Payload {
                        msg: &encrypted.wrapped_key,
                        aad,
                    },
                )
                .map_err(|_| VaultError::Encryption)?,
        );
        let data_cipher =
            Aes256Gcm::new_from_slice(&data_key).map_err(|_| VaultError::Encryption)?;
        Ok(Zeroizing::new(
            data_cipher
                .decrypt(
                    Nonce::from_slice(&encrypted.nonce),
                    Payload {
                        msg: &encrypted.ciphertext,
                        aad,
                    },
                )
                .map_err(|_| VaultError::Encryption)?,
        ))
    }
}

fn random<const N: usize>() -> Result<Zeroizing<[u8; N]>, VaultError> {
    let mut output = Zeroizing::new([0; N]);
    getrandom::fill(&mut *output).map_err(|_| VaultError::Encryption)?;
    Ok(output)
}
