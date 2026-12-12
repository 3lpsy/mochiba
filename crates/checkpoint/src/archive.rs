use base64::{Engine as _, engine::general_purpose::STANDARD};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io::Read};

pub const MAX_FILES: usize = 4096;
pub const MAX_FILE_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_WORKSPACE_BYTES: usize = 32 * 1024 * 1024;
pub(crate) const MAX_PACKED: usize = 4 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
#[error("invalid workspace checkpoint or checkpoint size limit reached")]
pub struct ArchiveError;

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CheckpointFile {
    data: String,
    pub is_executable: bool,
    #[serde(default)]
    pub is_directory: bool,
}
impl CheckpointFile {
    pub fn directory() -> Self {
        Self {
            data: String::new(),
            is_executable: false,
            is_directory: true,
        }
    }
    pub fn new(bytes: &[u8], is_executable: bool) -> Result<Self, ArchiveError> {
        if bytes.len() > MAX_FILE_BYTES {
            return Err(ArchiveError);
        }
        Ok(Self {
            data: STANDARD.encode(bytes),
            is_directory: false,
            is_executable,
        })
    }
    pub fn bytes(&self) -> Result<Vec<u8>, ArchiveError> {
        if self.is_directory && (!self.data.is_empty() || self.is_executable) {
            return Err(ArchiveError);
        }
        if self.data.len() > MAX_FILE_BYTES.div_ceil(3) * 4 {
            return Err(ArchiveError);
        }
        STANDARD.decode(&self.data).map_err(|_| ArchiveError)
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PackedWorkspace(pub(crate) String);
impl std::fmt::Debug for PackedWorkspace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PackedWorkspace")
            .field("encoded_bytes", &self.0.len())
            .finish()
    }
}
impl PackedWorkspace {
    pub fn pack(files: &BTreeMap<String, CheckpointFile>) -> Result<Self, ArchiveError> {
        ensure_files(files)?;
        let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
        serde_json::to_writer(&mut encoder, files).map_err(|_| ArchiveError)?;
        let data = encoder.finish().map_err(|_| ArchiveError)?;
        if data.len() > MAX_PACKED {
            return Err(ArchiveError);
        }
        Ok(Self(STANDARD.encode(data)))
    }
    pub fn encoded_bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }
    pub fn is_bounded(&self) -> bool {
        !self.0.is_empty() && self.0.len() <= MAX_PACKED.div_ceil(3) * 4
    }
    pub fn unpack(&self) -> Result<BTreeMap<String, CheckpointFile>, ArchiveError> {
        if !self.is_bounded() {
            return Err(ArchiveError);
        }
        let data = STANDARD.decode(&self.0).map_err(|_| ArchiveError)?;
        let limit = (MAX_WORKSPACE_BYTES * 2) as u64;
        let mut decoder = GzDecoder::new(data.as_slice()).take(limit + 1);
        let files = serde_json::from_reader(&mut decoder).map_err(|_| ArchiveError)?;
        if decoder.limit() == 0 {
            return Err(ArchiveError);
        }
        ensure_files(&files)?;
        Ok(files)
    }
}
fn ensure_files(files: &BTreeMap<String, CheckpointFile>) -> Result<(), ArchiveError> {
    if files.len() > MAX_FILES {
        return Err(ArchiveError);
    }
    let mut size = 0;
    for (path, file) in files {
        if !crate::is_checkpoint_path(path)
            || std::path::Path::new(path)
                .ancestors()
                .skip(1)
                .any(|parent| {
                    parent
                        .to_str()
                        .is_some_and(|p| files.get(p).is_some_and(|f| !f.is_directory))
                })
        {
            return Err(ArchiveError);
        }
        size += file.bytes()?.len();
        if size > MAX_WORKSPACE_BYTES {
            return Err(ArchiveError);
        }
    }
    Ok(())
}
