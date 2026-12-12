use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::EgressError;

pub const MAX_AGENT_PACKET_BYTES: usize = 256 * 1024;

/// Zero-copy reader for RFC 4251 SSH binary wire encoding.
pub struct SshReader<'a> {
    data: &'a [u8],
    offset: usize,
}

impl<'a> SshReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, offset: 0 }
    }

    pub fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.offset)
    }

    pub fn is_empty(&self) -> bool {
        self.remaining() == 0
    }

    pub fn offset(&self) -> usize {
        self.offset
    }

    pub fn read_u8(&mut self) -> Result<u8, EgressError> {
        let b = *self
            .data
            .get(self.offset)
            .ok_or_else(|| EgressError::SshProtocol("unexpected EOF reading u8".into()))?;
        self.offset += 1;
        Ok(b)
    }

    pub fn read_bool(&mut self) -> Result<bool, EgressError> {
        Ok(self.read_u8()? != 0)
    }

    pub fn read_u32(&mut self) -> Result<u32, EgressError> {
        let end = self
            .offset
            .checked_add(4)
            .ok_or_else(|| EgressError::SshProtocol("offset overflow".into()))?;
        let slice = self
            .data
            .get(self.offset..end)
            .ok_or_else(|| EgressError::SshProtocol("unexpected EOF reading u32".into()))?;
        self.offset = end;
        Ok(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
    }

    pub fn read_u64(&mut self) -> Result<u64, EgressError> {
        let end = self
            .offset
            .checked_add(8)
            .ok_or_else(|| EgressError::SshProtocol("offset overflow".into()))?;
        let slice = self
            .data
            .get(self.offset..end)
            .ok_or_else(|| EgressError::SshProtocol("unexpected EOF reading u64".into()))?;
        self.offset = end;
        let bytes: [u8; 8] = slice
            .try_into()
            .map_err(|_| EgressError::SshProtocol("invalid u64".into()))?;
        Ok(u64::from_be_bytes(bytes))
    }

    pub fn read_bytes(&mut self) -> Result<&'a [u8], EgressError> {
        let len = usize::try_from(self.read_u32()?)
            .map_err(|_| EgressError::SshProtocol("length overflow".into()))?;
        let end = self
            .offset
            .checked_add(len)
            .ok_or_else(|| EgressError::SshProtocol("slice overflow".into()))?;
        let slice = self
            .data
            .get(self.offset..end)
            .ok_or_else(|| EgressError::SshProtocol("unexpected EOF reading string".into()))?;
        self.offset = end;
        Ok(slice)
    }

    pub fn read_str(&mut self) -> Result<&'a str, EgressError> {
        let bytes = self.read_bytes()?;
        std::str::from_utf8(bytes)
            .map_err(|_| EgressError::SshProtocol("non-UTF8 SSH wire string".into()))
    }
}

/// Builder for RFC 4251 SSH wire payloads.
#[derive(Default)]
pub struct SshWriter {
    buf: Vec<u8>,
}

impl SshWriter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn write_u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    pub fn write_u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    pub fn write_bytes(&mut self, data: &[u8]) {
        let len = u32::try_from(data.len()).unwrap_or(u32::MAX);
        self.write_u32(len);
        self.buf.extend_from_slice(data);
    }

    pub fn write_str(&mut self, s: &str) {
        self.write_bytes(s.as_bytes());
    }

    pub fn write_mpint(&mut self, big_endian_unsigned: &[u8]) {
        let trimmed = strip_leading_zeros(big_endian_unsigned);
        if trimmed.is_empty() {
            self.write_u32(0);
        } else if (trimmed[0] & 0x80) != 0 {
            let len = u32::try_from(trimmed.len() + 1).unwrap_or(u32::MAX);
            self.write_u32(len);
            self.buf.push(0x00);
            self.buf.extend_from_slice(trimmed);
        } else {
            self.write_bytes(trimmed);
        }
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.buf
    }
}

pub(crate) fn strip_leading_zeros(bytes: &[u8]) -> &[u8] {
    let first = bytes.iter().position(|&b| b != 0).unwrap_or(bytes.len());
    &bytes[first..]
}

/// Reads one length-prefixed OpenSSH agent packet (`u32 len || payload`). Returns `None` on EOF.
pub async fn read_agent_packet<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<Option<Vec<u8>>, EgressError> {
    let mut len_buf = [0_u8; 4];
    let first = reader.read(&mut len_buf[..1]).await?;
    if first == 0 {
        return Ok(None);
    }
    reader.read_exact(&mut len_buf[1..]).await?;
    let len = usize::try_from(u32::from_be_bytes(len_buf))
        .map_err(|_| EgressError::SshProtocol("packet length overflow".into()))?;
    if len == 0 || len > MAX_AGENT_PACKET_BYTES {
        return Err(EgressError::SshProtocol(
            "SSH agent packet length out of bounds".into(),
        ));
    }
    let mut payload = vec![0_u8; len];
    reader.read_exact(&mut payload).await?;
    Ok(Some(payload))
}

/// Writes one length-prefixed OpenSSH agent packet.
pub async fn write_agent_packet<W: AsyncWrite + Unpin>(
    writer: &mut W,
    payload: &[u8],
) -> Result<(), EgressError> {
    let len = u32::try_from(payload.len())
        .map_err(|_| EgressError::SshProtocol("response packet too large".into()))?;
    writer.write_all(&len.to_be_bytes()).await?;
    writer.write_all(payload).await?;
    writer.flush().await?;
    Ok(())
}
