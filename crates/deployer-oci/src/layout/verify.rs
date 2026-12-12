use std::fs::File;
use std::io::{self, Read};

use deployer::DeployError;
use sha2::{Digest, Sha256};

use super::resolve::LayerBlob;
use crate::safety::open_regular_nofollow;

/// Streaming reader that verifies exact SHA-256 digest and size while reading a layer blob.
pub(crate) struct VerifyingReader<R> {
    inner: R,
    hasher: Sha256,
    expected_hex: String,
    expected_size: Option<u64>,
    max_bytes: u64,
    bytes_read: u64,
}

impl VerifyingReader<File> {
    pub(crate) fn open(layer: &LayerBlob, max_bytes: u64) -> Result<Self, DeployError> {
        let file = open_regular_nofollow(&layer.blob_path)?;
        let meta = file.metadata().map_err(|_| DeployError::Unavailable)?;
        let len = meta.len();
        if len > max_bytes || layer.expected_size.is_some_and(|expected| expected != len) {
            return Err(DeployError::Invalid);
        }
        Ok(Self {
            inner: file,
            hasher: Sha256::new(),
            expected_hex: layer.digest_hex.clone(),
            expected_size: layer.expected_size,
            max_bytes,
            bytes_read: 0,
        })
    }
}

impl<R: Read> VerifyingReader<R> {
    /// Drain any trailing padding bytes and verify exact byte count and SHA-256 digest.
    pub(crate) fn finish(mut self) -> Result<(), DeployError> {
        let mut sink = [0_u8; 16 * 1024];
        loop {
            let count = self.read(&mut sink).map_err(|_| DeployError::Invalid)?;
            if count == 0 {
                break;
            }
        }
        if self
            .expected_size
            .is_some_and(|expected| self.bytes_read != expected)
        {
            return Err(DeployError::Invalid);
        }
        let actual = hex::encode(self.hasher.finalize());
        if actual != self.expected_hex {
            return Err(DeployError::Invalid);
        }
        Ok(())
    }
}

impl<R: Read> Read for VerifyingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let count = self.inner.read(buf)?;
        if count == 0 {
            return Ok(0);
        }
        let next = self
            .bytes_read
            .checked_add(count as u64)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "layer byte overflow"))?;
        if next > self.max_bytes {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "layer exceeded size cap",
            ));
        }
        self.bytes_read = next;
        self.hasher.update(&buf[..count]);
        Ok(count)
    }
}
