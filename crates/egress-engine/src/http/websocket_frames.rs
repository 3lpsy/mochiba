use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use zeroize::Zeroizing;

use crate::inject::ResponseScrubber;

const DEFAULT_WS_IDLE_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_WS_FRAME_PAYLOAD: usize = 16 * 1024 * 1024;

pub(super) struct WsRelayResult {
    pub(super) bytes_sent: u64,
    pub(super) bytes_received: u64,
    pub(super) scrubbed: bool,
    pub(super) leaked_slot: Option<String>,
}

/// Fast-path bidirectional WebSocket byte relay when no placeholders or scrubbers are active.
pub(super) async fn relay_ws_raw<A, B>(a: &mut A, b: &mut B) -> WsRelayResult
where
    A: AsyncRead + AsyncWrite + Unpin,
    B: AsyncRead + AsyncWrite + Unpin,
{
    let mut buf_a = vec![0_u8; 16 * 1024];
    let mut buf_b = vec![0_u8; 16 * 1024];
    let (mut sent, mut received) = (0_u64, 0_u64);
    loop {
        let step = tokio::time::timeout(DEFAULT_WS_IDLE_TIMEOUT, async {
            tokio::select! {
                res = a.read(&mut buf_a) => match res {
                    Ok(0) | Err(_) => false,
                    Ok(n) => {
                        if b.write_all(&buf_a[..n]).await.is_err() { return false; }
                        sent = sent.saturating_add(n as u64);
                        true
                    }
                },
                res = b.read(&mut buf_b) => match res {
                    Ok(0) | Err(_) => false,
                    Ok(n) => {
                        if a.write_all(&buf_b[..n]).await.is_err() { return false; }
                        received = received.saturating_add(n as u64);
                        true
                    }
                },
            }
        })
        .await;
        if !matches!(step, Ok(true)) {
            break;
        }
    }
    WsRelayResult {
        bytes_sent: sent,
        bytes_received: received,
        scrubbed: false,
        leaked_slot: None,
    }
}

/// RFC 6455 frame-aware WebSocket relay that blocks outbound placeholders and scrubs inbound secrets.
pub(super) async fn relay_ws_inspected<A, B>(
    client: A,
    upstream: B,
    leftover: Vec<u8>,
    forbidden: Vec<(String, Zeroizing<Vec<u8>>)>,
    scrubber: Option<ResponseScrubber>,
) -> WsRelayResult
where
    A: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    B: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut c_read, mut c_write) = tokio::io::split(client);
    let (mut u_read, mut u_write) = tokio::io::split(upstream);

    let out_task = tokio::spawn(async move {
        let mut sent = 0_u64;
        while let Ok(Some(frame)) = read_ws_frame(&mut c_read, &mut Vec::new()).await {
            for (slot, needle) in &forbidden {
                if !needle.is_empty() && contains_subslice(&frame.payload, needle) {
                    return (sent, Some(slot.clone()));
                }
            }
            if write_ws_frame(&mut u_write, &frame).await.is_err() {
                break;
            }
            sent = sent.saturating_add(frame.payload.len() as u64);
        }
        (sent, None)
    });

    let in_task = tokio::spawn(async move {
        let mut received = 0_u64;
        let mut was_scrubbed = false;
        let mut prebuf = leftover;
        while let Ok(Some(mut frame)) = read_ws_frame(&mut u_read, &mut prebuf).await {
            if let Some(ref sc) = scrubber {
                let (clean, hit) = sc.scrub_slice_complete(&frame.payload);
                if hit {
                    frame.payload = clean;
                    frame.mask = None;
                    was_scrubbed = true;
                }
            }
            if write_ws_frame(&mut c_write, &frame).await.is_err() {
                break;
            }
            received = received.saturating_add(frame.payload.len() as u64);
        }
        (received, was_scrubbed)
    });

    let (out_res, in_res) = tokio::join!(out_task, in_task);
    let (bytes_sent, leaked_slot) = out_res.unwrap_or((0, None));
    let (bytes_received, was_scrubbed) = in_res.unwrap_or((0, false));
    WsRelayResult {
        bytes_sent,
        bytes_received,
        scrubbed: was_scrubbed,
        leaked_slot,
    }
}

struct WsFrame {
    first_byte: u8,
    mask: Option<[u8; 4]>,
    payload: Vec<u8>,
}

async fn read_ws_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
    prebuf: &mut Vec<u8>,
) -> Result<Option<WsFrame>, std::io::Error> {
    let mut hdr = [0_u8; 2];
    let first_ok = tokio::time::timeout(
        DEFAULT_WS_IDLE_TIMEOUT,
        read_exact_prebuf(reader, prebuf, &mut hdr),
    )
    .await;
    match first_ok {
        Ok(Ok(())) => {}
        Ok(Err(err)) if err.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Ok(Err(err)) => return Err(err),
        Err(_) => return Ok(None),
    }
    let masked = (hdr[1] & 0x80) != 0;
    let len_code = hdr[1] & 0x7f;
    let payload_len: usize = match len_code {
        0..=125 => usize::from(len_code),
        126 => {
            let mut b = [0_u8; 2];
            read_exact_prebuf(reader, prebuf, &mut b).await?;
            usize::from(u16::from_be_bytes(b))
        }
        _ => {
            let mut b = [0_u8; 8];
            read_exact_prebuf(reader, prebuf, &mut b).await?;
            usize::try_from(u64::from_be_bytes(b)).unwrap_or(usize::MAX)
        }
    };
    if payload_len > MAX_WS_FRAME_PAYLOAD {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "WS frame exceeds 16 MiB",
        ));
    }
    let mask = if masked {
        let mut m = [0_u8; 4];
        read_exact_prebuf(reader, prebuf, &mut m).await?;
        Some(m)
    } else {
        None
    };
    let mut payload = vec![0_u8; payload_len];
    read_exact_prebuf(reader, prebuf, &mut payload).await?;
    if let Some(m) = mask {
        for (i, byte) in payload.iter_mut().enumerate() {
            *byte ^= m[i & 3];
        }
    }
    Ok(Some(WsFrame {
        first_byte: hdr[0],
        mask,
        payload,
    }))
}

async fn write_ws_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    frame: &WsFrame,
) -> Result<(), std::io::Error> {
    let mut header = Vec::with_capacity(14);
    header.push(frame.first_byte);
    let mask_bit = if frame.mask.is_some() { 0x80 } else { 0x00 };
    let len = frame.payload.len();
    if len <= 125 {
        header.push(mask_bit | u8::try_from(len).unwrap_or(125));
    } else if let Ok(len16) = u16::try_from(len) {
        header.push(mask_bit | 0x7e);
        header.extend_from_slice(&len16.to_be_bytes());
    } else {
        header.push(mask_bit | 0x7f);
        header.extend_from_slice(&(len as u64).to_be_bytes());
    }
    if let Some(m) = frame.mask {
        header.extend_from_slice(&m);
        writer.write_all(&header).await?;
        let mut masked = frame.payload.clone();
        for (i, byte) in masked.iter_mut().enumerate() {
            *byte ^= m[i & 3];
        }
        writer.write_all(&masked).await?;
    } else {
        writer.write_all(&header).await?;
        writer.write_all(&frame.payload).await?;
    }
    writer.flush().await
}

async fn read_exact_prebuf<R: AsyncRead + Unpin>(
    reader: &mut R,
    prebuf: &mut Vec<u8>,
    dst: &mut [u8],
) -> Result<(), std::io::Error> {
    let take = prebuf.len().min(dst.len());
    if take > 0 {
        dst[..take].copy_from_slice(&prebuf[..take]);
        prebuf.drain(..take);
    }
    if take < dst.len() {
        reader.read_exact(&mut dst[take..]).await?;
    }
    Ok(())
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack.len() >= needle.len()
        && haystack.windows(needle.len()).any(|w| w == needle)
}
