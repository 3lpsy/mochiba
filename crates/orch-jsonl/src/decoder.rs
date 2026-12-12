use bytes::{Buf, BytesMut};

use crate::FrameError;

/// Incremental line decoder with a hard memory bound.
#[derive(Debug)]
pub struct LineDecoder {
    buffer: BytesMut,
    max_line_bytes: usize,
}

impl LineDecoder {
    pub fn new(max_line_bytes: usize) -> Result<Self, FrameError> {
        if max_line_bytes == 0 {
            return Err(FrameError::TooLarge { limit: 0 });
        }
        Ok(Self {
            buffer: BytesMut::new(),
            max_line_bytes,
        })
    }

    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<Vec<u8>>, FrameError> {
        if self.buffer.len().saturating_add(chunk.len()) > self.max_line_bytes
            && !chunk.contains(&b'\n')
        {
            return Err(FrameError::TooLarge {
                limit: self.max_line_bytes,
            });
        }
        self.buffer.extend_from_slice(chunk);
        let mut lines = Vec::new();
        while let Some(newline) = self.buffer.iter().position(|byte| *byte == b'\n') {
            if newline > self.max_line_bytes {
                return Err(FrameError::TooLarge {
                    limit: self.max_line_bytes,
                });
            }
            let mut line = self.buffer.split_to(newline + 1).to_vec();
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if !line.is_empty() {
                lines.push(line);
            }
        }
        if self.buffer.len() > self.max_line_bytes {
            return Err(FrameError::TooLarge {
                limit: self.max_line_bytes,
            });
        }
        Ok(lines)
    }

    pub fn ensure_finished(&mut self) -> Result<(), FrameError> {
        if self.buffer.iter().all(u8::is_ascii_whitespace) {
            self.buffer.clear();
            Ok(())
        } else {
            Err(FrameError::Incomplete)
        }
    }

    pub fn clear(&mut self) {
        self.buffer.clear();
    }

    pub fn buffered_len(&self) -> usize {
        self.buffer.remaining()
    }
}
