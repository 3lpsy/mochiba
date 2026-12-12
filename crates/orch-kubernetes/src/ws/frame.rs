use bytes::Bytes;
use orch_runtime::RuntimeError;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const MAX_WS_FRAME_BYTES: usize = 1_048_576;
const MAX_CONTROL_FRAME_BYTES: usize = 125;

#[derive(Debug)]
pub(crate) enum WsFrame {
    Binary(Bytes),
    Ping(Bytes),
    Close,
}

/// Stateful RFC 6455 frame reader that preserves fragment assembly across interleaved control frames.
pub(crate) struct FrameReader {
    buffered: Vec<u8>,
    message: Vec<u8>,
    message_opcode: Option<u8>,
}

impl FrameReader {
    pub(crate) fn new(buffered: Vec<u8>) -> Self {
        Self {
            buffered,
            message: Vec::new(),
            message_opcode: None,
        }
    }

    pub(crate) async fn next_frame<R: AsyncRead + Unpin>(
        &mut self,
        reader: &mut R,
    ) -> Result<Option<WsFrame>, RuntimeError> {
        loop {
            let Some(head) = read_exact_or_eof(reader, &mut self.buffered, 2).await? else {
                if self.message_opcode.is_some() {
                    return Err(RuntimeError::Backend(
                        "Kubernetes attach closed mid-fragment".into(),
                    ));
                }
                return Ok(None);
            };
            let is_fin = head[0] & 0x80 != 0;
            let opcode = head[0] & 0x0f;
            let is_masked = head[1] & 0x80 != 0;
            let payload_len = read_payload_len(reader, &mut self.buffered, head[1] & 0x7f).await?;
            let is_control = opcode >= 0x8;
            if is_control && (!is_fin || payload_len > MAX_CONTROL_FRAME_BYTES) {
                return Err(RuntimeError::Backend(
                    "invalid WebSocket control frame from Kubernetes attach".into(),
                ));
            }
            if payload_len > MAX_WS_FRAME_BYTES
                || (!is_control && self.message.len() + payload_len > MAX_WS_FRAME_BYTES)
            {
                return Err(RuntimeError::OutputTooLarge);
            }
            let mask = if is_masked {
                let m = read_exact_bytes(reader, &mut self.buffered, 4).await?;
                Some([m[0], m[1], m[2], m[3]])
            } else {
                None
            };
            let mut payload = read_exact_bytes(reader, &mut self.buffered, payload_len).await?;
            if let Some(mask) = mask {
                for (index, byte) in payload.iter_mut().enumerate() {
                    *byte ^= mask[index % 4];
                }
            }
            match opcode {
                0x8 => return Ok(Some(WsFrame::Close)),
                0x9 => return Ok(Some(WsFrame::Ping(Bytes::from(payload)))),
                0xa => continue,
                0x0 => {
                    if self.message_opcode.is_none() {
                        return Err(RuntimeError::Backend(
                            "unexpected WebSocket continuation frame".into(),
                        ));
                    }
                    self.message.extend_from_slice(&payload);
                }
                0x1 | 0x2 => {
                    if self.message_opcode.is_some() {
                        return Err(RuntimeError::Backend(
                            "received new WebSocket data frame while fragment was open".into(),
                        ));
                    }
                    self.message_opcode = Some(opcode);
                    self.message = payload;
                }
                _ => {
                    return Err(RuntimeError::Backend(
                        "unsupported WebSocket opcode from Kubernetes attach".into(),
                    ));
                }
            }
            if is_fin {
                self.message_opcode = None;
                let completed = std::mem::take(&mut self.message);
                return Ok(Some(WsFrame::Binary(Bytes::from(completed))));
            }
        }
    }
}

pub(crate) async fn send_client_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    opcode: u8,
    payload: &[u8],
) -> Result<(), RuntimeError> {
    let mut mask = [0u8; 4];
    getrandom::fill(&mut mask)
        .map_err(|_| RuntimeError::Backend("random generator failed for WebSocket mask".into()))?;
    let mut header = Vec::with_capacity(14);
    header.push(0x80 | (opcode & 0x0f));
    let len = payload.len();
    if len <= 125 {
        #[allow(clippy::cast_possible_truncation)]
        header.push(0x80 | (len as u8));
    } else if let Ok(len16) = u16::try_from(len) {
        header.push(0x80 | 0x7e);
        header.extend_from_slice(&len16.to_be_bytes());
    } else {
        header.push(0x80 | 0x7f);
        header.extend_from_slice(&(len as u64).to_be_bytes());
    }
    header.extend_from_slice(&mask);
    let mut masked = Vec::with_capacity(len);
    for (index, &byte) in payload.iter().enumerate() {
        masked.push(byte ^ mask[index % 4]);
    }
    writer
        .write_all(&header)
        .await
        .map_err(|error| RuntimeError::io("write Kubernetes attach frame header", error))?;
    writer
        .write_all(&masked)
        .await
        .map_err(|error| RuntimeError::io("write Kubernetes attach frame body", error))?;
    writer
        .flush()
        .await
        .map_err(|error| RuntimeError::io("flush Kubernetes attach frame", error))
}

async fn read_payload_len<R: AsyncRead + Unpin>(
    reader: &mut R,
    buffered: &mut Vec<u8>,
    indicator: u8,
) -> Result<usize, RuntimeError> {
    match indicator {
        126 => {
            let bytes = read_exact_bytes(reader, buffered, 2).await?;
            Ok(usize::from(u16::from_be_bytes([bytes[0], bytes[1]])))
        }
        127 => {
            let bytes = read_exact_bytes(reader, buffered, 8).await?;
            let raw = u64::from_be_bytes([
                bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
            ]);
            usize::try_from(raw).map_err(|_| RuntimeError::OutputTooLarge)
        }
        small => Ok(usize::from(small)),
    }
}

async fn read_exact_or_eof<R: AsyncRead + Unpin>(
    reader: &mut R,
    buffered: &mut Vec<u8>,
    count: usize,
) -> Result<Option<Vec<u8>>, RuntimeError> {
    if buffered.is_empty() {
        let mut first = [0u8; 1];
        let read = reader
            .read(&mut first)
            .await
            .map_err(|error| RuntimeError::io("read Kubernetes attach stream", error))?;
        if read == 0 {
            return Ok(None);
        }
        buffered.push(first[0]);
    }
    read_exact_bytes(reader, buffered, count).await.map(Some)
}

async fn read_exact_bytes<R: AsyncRead + Unpin>(
    reader: &mut R,
    buffered: &mut Vec<u8>,
    count: usize,
) -> Result<Vec<u8>, RuntimeError> {
    let mut out = Vec::with_capacity(count);
    let from_buf = buffered.len().min(count);
    out.extend(buffered.drain(..from_buf));
    if out.len() < count {
        let start = out.len();
        out.resize(count, 0);
        reader
            .read_exact(&mut out[start..])
            .await
            .map_err(|error| RuntimeError::io("read Kubernetes attach stream", error))?;
    }
    Ok(out)
}
