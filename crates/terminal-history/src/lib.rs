//! Bounded PTY replay shared by the gateway's terminal readers.
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_LINES: usize = 5000;
const MAX_CHUNKS: usize = 8192;
const PAGE_BYTES: usize = 32 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerminalChunk {
    pub sequence: u64,
    pub bytes: Vec<u8>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerminalPage {
    pub chunks: Vec<TerminalChunk>,
    pub next: u64,
    pub is_closed: bool,
    pub is_running: bool,
    #[serde(default)]
    pub history_lost: bool,
}

struct Retained {
    chunk: TerminalChunk,
    lines: usize,
}
#[derive(Default)]
pub struct History {
    chunks: VecDeque<Retained>,
    bytes: usize,
    lines: usize,
    latest: u64,
    lost_through: u64,
}

impl History {
    pub fn latest(&self) -> u64 {
        self.latest
    }
    pub fn lost_through(&self) -> u64 {
        self.lost_through
    }
    pub fn retained_bytes(&self) -> usize {
        self.bytes
    }
    pub fn discard_oldest(&mut self) {
        if let Some(row) = self.chunks.pop_front() {
            self.bytes -= row.chunk.bytes.len();
            self.lines -= row.lines;
            self.lost_through = row.chunk.sequence;
        }
    }
    pub fn append(&mut self, sequence: u64, mut bytes: Vec<u8>) -> bool {
        if self.latest.checked_add(1) != Some(sequence) || bytes.is_empty() {
            return false;
        }
        let mut preserve_from = bytes.len().saturating_sub(MAX_BYTES);
        let mut lines = 0;
        for (offset, &byte) in bytes[preserve_from..].iter().enumerate().rev() {
            if byte == b'\n' {
                if lines == MAX_LINES {
                    preserve_from += offset + 1;
                    break;
                }
                lines += 1;
            }
        }
        if preserve_from > 0 {
            bytes.drain(..preserve_from);
        }
        while !self.chunks.is_empty()
            && (self.bytes + bytes.len() > MAX_BYTES
                || self.lines + lines > MAX_LINES
                || self.chunks.len() >= MAX_CHUNKS)
        {
            self.discard_oldest();
        }
        if preserve_from > 0 {
            self.lost_through = sequence;
        }
        self.bytes += bytes.len();
        self.lines += lines;
        self.latest = sequence;
        self.chunks.push_back(Retained {
            chunk: TerminalChunk { sequence, bytes },
            lines,
        });
        true
    }

    pub fn page(&self, after: u64, closed: bool) -> Option<TerminalPage> {
        if after > self.latest {
            return None;
        }
        let i = self.chunks.partition_point(|r| r.chunk.sequence <= after);
        let mut bytes = 0;
        let chunks: Vec<_> = self
            .chunks
            .range(i..)
            .take_while(|row| {
                if bytes > 0 && bytes + row.chunk.bytes.len() > PAGE_BYTES {
                    return false;
                }
                bytes += row.chunk.bytes.len();
                true
            })
            .map(|row| row.chunk.clone())
            .collect();
        let next = chunks.last().map_or(self.latest, |row| row.sequence);
        Some(TerminalPage {
            chunks,
            next,
            is_running: !closed,
            is_closed: closed && next == self.latest,
            history_lost: after < self.lost_through,
        })
    }
}
#[cfg(test)]
mod tests;
