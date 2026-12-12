use std::io::{self, Write};

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::CoreError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ReceiptFingerprint([u8; 32]);

impl ReceiptFingerprint {
    pub(crate) fn encode(value: &impl Serialize) -> Result<Self, CoreError> {
        let mut writer = DigestWriter(Sha256::new());
        serde_json::to_writer(&mut writer, value).map_err(CoreError::ReceiptEncoding)?;
        Ok(Self(writer.0.finalize().into()))
    }

    pub(crate) fn as_bytes(self) -> [u8; 32] {
        self.0
    }

    pub(crate) fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }
}

struct DigestWriter(Sha256);

impl Write for DigestWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
