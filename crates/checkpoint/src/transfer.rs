use crate::{ArchiveError, PackedWorkspace, archive::MAX_PACKED};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const CHECKPOINT_CHUNK_BYTES: usize = 256 * 1024;
const MAX_ENCODED: usize = MAX_PACKED.div_ceil(3) * 4;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveManifest {
    pub sha256: String,
    pub encoded_bytes: usize,
}

impl ArchiveManifest {
    pub fn is_valid(&self) -> bool {
        (4..=MAX_ENCODED).contains(&self.encoded_bytes)
            && self.encoded_bytes.is_multiple_of(4)
            && self.sha256.len() == 64
            && self
                .sha256
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    }

    pub fn chunk_count(&self) -> usize {
        self.encoded_bytes.div_ceil(CHECKPOINT_CHUNK_BYTES)
    }
}

impl PackedWorkspace {
    pub fn manifest(&self) -> ArchiveManifest {
        ArchiveManifest {
            sha256: format!("{:x}", Sha256::digest(self.encoded_bytes())),
            encoded_bytes: self.encoded_bytes().len(),
        }
    }
}

pub struct ArchiveParts {
    manifest: ArchiveManifest,
    data: Vec<u8>,
}

impl ArchiveParts {
    pub fn new(manifest: ArchiveManifest) -> Result<Self, ArchiveError> {
        if !manifest.is_valid() {
            return Err(ArchiveError);
        }
        Ok(Self {
            manifest,
            data: Vec::new(),
        })
    }

    pub fn push(&mut self, index: usize, part: &[u8]) -> Result<(), ArchiveError> {
        let left = self.manifest.encoded_bytes - self.data.len();
        if left == 0
            || index != self.data.len() / CHECKPOINT_CHUNK_BYTES
            || part.len() != left.min(CHECKPOINT_CHUNK_BYTES)
            || !part.is_ascii()
        {
            return Err(ArchiveError);
        }
        self.data.extend_from_slice(part);
        Ok(())
    }

    pub fn is_complete(&self) -> bool {
        self.data.len() == self.manifest.encoded_bytes
    }

    pub fn finish(self) -> Result<PackedWorkspace, ArchiveError> {
        if !self.is_complete()
            || format!("{:x}", Sha256::digest(&self.data)) != self.manifest.sha256
        {
            return Err(ArchiveError);
        }
        Ok(PackedWorkspace(
            String::from_utf8(self.data).map_err(|_| ArchiveError)?,
        ))
    }
}

#[cfg(test)]
mod tests;
