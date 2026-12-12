use std::fs;
use std::io::{self, Read, Write};

use deployer::DeployError;

const COPY_BUF_BYTES: usize = 64 * 1024;

pub(super) fn copy_exact_len<R: Read>(
    src: &mut R,
    dst: &mut fs::File,
    expected_len: u64,
) -> Result<(), DeployError> {
    let mut buf = vec![0_u8; COPY_BUF_BYTES];
    let mut written = 0_u64;
    loop {
        let count = src.read(&mut buf).map_err(|_| DeployError::Invalid)?;
        if count == 0 {
            break;
        }
        written = written
            .checked_add(count as u64)
            .ok_or(DeployError::Invalid)?;
        if written > expected_len {
            return Err(DeployError::Invalid);
        }
        dst.write_all(&buf[..count])
            .map_err(|_| DeployError::Unavailable)?;
    }
    if written != expected_len {
        return Err(DeployError::Invalid);
    }
    Ok(())
}

pub(super) fn read_up_to<R: Read>(reader: &mut R, buf: &mut [u8]) -> Result<usize, DeployError> {
    let mut filled = 0;
    while filled < buf.len() {
        let n = reader
            .read(&mut buf[filled..])
            .map_err(|_| DeployError::Invalid)?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    Ok(filled)
}

pub(super) struct PrefixReader<R> {
    pub(super) prefix: [u8; 2],
    pub(super) pos: usize,
    pub(super) len: usize,
    pub(super) inner: R,
}

impl<R: Read> Read for PrefixReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos < self.len {
            let avail = self.len - self.pos;
            let count = avail.min(buf.len());
            buf[..count].copy_from_slice(&self.prefix[self.pos..self.pos + count]);
            self.pos += count;
            return Ok(count);
        }
        self.inner.read(buf)
    }
}

pub(super) struct BoundedReader<R> {
    inner: R,
    remaining: u64,
}

impl<R> BoundedReader<R> {
    pub(super) const fn new(inner: R, limit: u64) -> Self {
        Self {
            inner,
            remaining: limit,
        }
    }

    pub(super) fn into_inner(self) -> R {
        self.inner
    }
}

impl<R: Read> Read for BoundedReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let count = self.inner.read(buf)?;
        let read_u64 = count as u64;
        if read_u64 > self.remaining {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "decompressed layer exceeded safety cap",
            ));
        }
        self.remaining -= read_u64;
        Ok(count)
    }
}
