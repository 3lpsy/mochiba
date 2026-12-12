use crate::{ControlError, Frame, MAX_FRAME_BYTES, PROTOCOL_VERSION};
use mochiba_checkpoint::{ArchiveManifest, ArchiveParts, CHECKPOINT_CHUNK_BYTES, PackedWorkspace};
use serde::{Serialize, de::DeserializeOwned};

// Peers using the original protocol can still exchange every archive that fit one frame.
pub const MAX_INLINE_CHECKPOINT_BYTES: usize = (640 * 1024_usize).div_ceil(3) * 4;

impl Frame {
    pub fn message<T: Serialize>(message: &T) -> Result<Self, ControlError> {
        let json = serde_json::to_vec(message).map_err(|_| ControlError::Invalid)?;
        if json.len() > MAX_FRAME_BYTES {
            return Err(ControlError::Invalid);
        }
        Ok(Self {
            protocol_version: PROTOCOL_VERSION,
            json,
            ..Default::default()
        })
    }

    pub fn decode<T: DeserializeOwned>(&self) -> Result<T, ControlError> {
        if self.protocol_version != PROTOCOL_VERSION
            || self.json.len() > MAX_FRAME_BYTES
            || !self.checkpoint_header.is_empty()
            || self.checkpoint_index.is_some()
        {
            return Err(ControlError::Invalid);
        }
        serde_json::from_slice(&self.json).map_err(|_| ControlError::Invalid)
    }
}

pub fn checkpoint_frames<'a, T: Serialize>(
    header: &T,
    manifest: &ArchiveManifest,
    workspace: &'a PackedWorkspace,
) -> Result<impl Iterator<Item = Frame> + 'a, ControlError> {
    if !manifest.is_valid() || manifest.encoded_bytes != workspace.encoded_bytes().len() {
        return Err(ControlError::Invalid);
    }
    let checkpoint_header =
        serde_json::to_vec(&(header, manifest)).map_err(|_| ControlError::Invalid)?;
    if checkpoint_header.len() > MAX_FRAME_BYTES {
        return Err(ControlError::Invalid);
    }
    let start = Frame {
        protocol_version: PROTOCOL_VERSION,
        checkpoint_header,
        ..Default::default()
    };
    let parts = workspace
        .encoded_bytes()
        .chunks(CHECKPOINT_CHUNK_BYTES)
        .zip(0_u32..)
        .map(|(part, index)| Frame {
            protocol_version: PROTOCOL_VERSION,
            checkpoint_index: Some(index),
            json: part.to_vec(),
            ..Default::default()
        });
    Ok(std::iter::once(start).chain(parts))
}

pub struct CheckpointFrames<T> {
    pub header: T,
    parts: ArchiveParts,
}

impl<T: DeserializeOwned> CheckpointFrames<T> {
    pub fn start(frame: &Frame) -> Result<(Self, ArchiveManifest), ControlError> {
        if frame.protocol_version != PROTOCOL_VERSION
            || !frame.json.is_empty()
            || frame.checkpoint_index.is_some()
            || frame.checkpoint_header.len() > MAX_FRAME_BYTES
        {
            return Err(ControlError::Invalid);
        }
        let (header, manifest): (T, ArchiveManifest) =
            serde_json::from_slice(&frame.checkpoint_header).map_err(|_| ControlError::Invalid)?;
        let parts = ArchiveParts::new(manifest.clone()).map_err(|_| ControlError::Invalid)?;
        Ok((Self { header, parts }, manifest))
    }

    pub fn push(&mut self, frame: &Frame) -> Result<bool, ControlError> {
        if frame.protocol_version != PROTOCOL_VERSION || !frame.checkpoint_header.is_empty() {
            return Err(ControlError::Invalid);
        }
        let index = frame.checkpoint_index.ok_or(ControlError::Invalid)?;
        self.parts
            .push(index as usize, &frame.json)
            .map_err(|_| ControlError::Invalid)?;
        Ok(self.parts.is_complete())
    }

    pub fn finish(self) -> Result<(T, PackedWorkspace), ControlError> {
        Ok((
            self.header,
            self.parts.finish().map_err(|_| ControlError::Invalid)?,
        ))
    }
}
