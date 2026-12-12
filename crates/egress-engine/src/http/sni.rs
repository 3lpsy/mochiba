use std::io;
use std::net::IpAddr;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, ReadBuf};

use crate::EgressError;

const MAX_CLIENT_HELLO_BYTES: usize = 16_384;
const CLIENT_HELLO_TIMEOUT: Duration = Duration::from_secs(10);
const TLS_HANDSHAKE_RECORD: u8 = 0x16;
const TLS_MAJOR_VERSION: u8 = 0x03;
const TLS_CLIENT_HELLO: u8 = 0x01;
const TLS_EXT_SERVER_NAME: u16 = 0x0000;
const SNI_HOST_NAME: u8 = 0x00;

/// Replays buffered initial bytes (such as TLS `ClientHello`) before reading from `inner`.
pub struct PrefixedStream<S> {
    prefix: Vec<u8>,
    offset: usize,
    inner: S,
}

impl<S> PrefixedStream<S> {
    pub fn new(prefix: Vec<u8>, inner: S) -> Self {
        Self {
            prefix,
            offset: 0,
            inner,
        }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for PrefixedStream<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if this.offset < this.prefix.len() {
            let remaining = &this.prefix[this.offset..];
            let take = remaining.len().min(buf.remaining());
            buf.put_slice(&remaining[..take]);
            this.offset += take;
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut this.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for PrefixedStream<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().inner).poll_write(cx, data)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}

/// Buffers a complete TLS `ClientHello` (including multi-record ML-KEM) and verifies SNI == host.
pub async fn read_and_verify_client_hello(
    stream: &mut (impl AsyncRead + Unpin),
    expected_host: &str,
) -> Result<Vec<u8>, EgressError> {
    let buffered = tokio::time::timeout(CLIENT_HELLO_TIMEOUT, read_client_hello(stream))
        .await
        .map_err(|_| EgressError::Tls("TLS ClientHello timed out".into()))??;
    let sni = parse_sni(&buffered.hello_body)?;
    ensure_sni_matches(expected_host, sni.as_deref())?;
    Ok(buffered.raw_records)
}

pub fn ensure_sni_matches(expected_host: &str, sni: Option<&str>) -> Result<(), EgressError> {
    if expected_host.parse::<IpAddr>().is_ok() {
        if sni.is_some() {
            return Err(EgressError::Denied(
                "TLS SNI must not be sent for IP literal destinations".into(),
            ));
        }
        return Ok(());
    }
    match sni {
        Some(value) if value.eq_ignore_ascii_case(expected_host) => Ok(()),
        _ => Err(EgressError::Denied(
            "TLS SNI does not match CONNECT host".into(),
        )),
    }
}

struct ClientHelloBuffer {
    raw_records: Vec<u8>,
    hello_body: Vec<u8>,
}

async fn read_client_hello(
    stream: &mut (impl AsyncRead + Unpin),
) -> Result<ClientHelloBuffer, EgressError> {
    let mut raw_records = Vec::with_capacity(1024);
    let mut handshake = Vec::with_capacity(1024);
    let mut expected_handshake_len: Option<usize> = None;

    loop {
        let mut header = [0_u8; 5];
        stream
            .read_exact(&mut header)
            .await
            .map_err(|_| EgressError::Tls("truncated TLS record header".into()))?;
        if header[0] != TLS_HANDSHAKE_RECORD || header[1] != TLS_MAJOR_VERSION {
            return Err(EgressError::Tls("expected TLS ClientHello record".into()));
        }
        let record_len = usize::from(u16::from_be_bytes([header[3], header[4]]));
        if record_len == 0 || raw_records.len() + 5 + record_len > MAX_CLIENT_HELLO_BYTES {
            return Err(EgressError::Tls("TLS ClientHello exceeds size cap".into()));
        }
        let start = raw_records.len();
        raw_records.extend_from_slice(&header);
        raw_records.resize(start + 5 + record_len, 0);
        stream
            .read_exact(&mut raw_records[start + 5..])
            .await
            .map_err(|_| EgressError::Tls("truncated TLS record body".into()))?;
        handshake.extend_from_slice(&raw_records[start + 5..]);

        if expected_handshake_len.is_none() && handshake.len() >= 4 {
            if handshake[0] != TLS_CLIENT_HELLO {
                return Err(EgressError::Tls("unexpected handshake message type".into()));
            }
            let body_len = (usize::from(handshake[1]) << 16)
                | (usize::from(handshake[2]) << 8)
                | usize::from(handshake[3]);
            let total = body_len
                .checked_add(4)
                .ok_or_else(|| EgressError::Tls("handshake length overflow".into()))?;
            if total > MAX_CLIENT_HELLO_BYTES {
                return Err(EgressError::Tls("ClientHello body exceeds limit".into()));
            }
            expected_handshake_len = Some(total);
        }
        if let Some(total) = expected_handshake_len
            && handshake.len() >= total
        {
            return Ok(ClientHelloBuffer {
                raw_records,
                hello_body: handshake[4..total].to_vec(),
            });
        }
    }
}

fn parse_sni(body: &[u8]) -> Result<Option<String>, EgressError> {
    let mut cursor = 34;
    if body.len() < cursor {
        return Err(EgressError::Tls("truncated ClientHello".into()));
    }
    let session_len = usize::from(*body.get(cursor).ok_or_else(tls_err)?);
    cursor = advance(cursor + 1, session_len, body.len())?;
    let suites_len = usize::from(read_u16(body, cursor)?);
    cursor = advance(cursor + 2, suites_len, body.len())?;
    let comp_len = usize::from(*body.get(cursor).ok_or_else(tls_err)?);
    cursor = advance(cursor + 1, comp_len, body.len())?;
    if cursor == body.len() {
        return Ok(None);
    }
    let ext_total = usize::from(read_u16(body, cursor)?);
    cursor += 2;
    let ext_end = advance(cursor, ext_total, body.len())?;
    if ext_end != body.len() {
        return Err(tls_err());
    }
    let mut found = None;
    while cursor < ext_end {
        let ext_type = read_u16(body, cursor)?;
        let ext_len = usize::from(read_u16(body, cursor + 2)?);
        let data_start = cursor + 4;
        let data_end = advance(data_start, ext_len, ext_end)?;
        if ext_type == TLS_EXT_SERVER_NAME {
            if found.is_some() {
                return Err(tls_err());
            }
            found = Some(parse_sni_ext(&body[data_start..data_end])?);
        }
        cursor = data_end;
    }
    Ok(found)
}

fn parse_sni_ext(data: &[u8]) -> Result<String, EgressError> {
    let list_len = usize::from(read_u16(data, 0)?);
    if list_len + 2 != data.len() {
        return Err(tls_err());
    }
    let mut cursor = 2;
    let mut host = None;
    while cursor < data.len() {
        let name_type = *data.get(cursor).ok_or_else(tls_err)?;
        let name_len = usize::from(read_u16(data, cursor + 1)?);
        let start = cursor + 3;
        let end = advance(start, name_len, data.len())?;
        if name_type == SNI_HOST_NAME {
            if host.is_some() || name_len == 0 || name_len > 253 {
                return Err(tls_err());
            }
            let text = std::str::from_utf8(&data[start..end]).map_err(|_| tls_err())?;
            if !text.is_ascii() {
                return Err(tls_err());
            }
            host = Some(text.to_ascii_lowercase());
        }
        cursor = end;
    }
    host.ok_or_else(tls_err)
}

fn read_u16(slice: &[u8], offset: usize) -> Result<u16, EgressError> {
    let bytes: [u8; 2] = slice
        .get(offset..offset + 2)
        .ok_or_else(tls_err)?
        .try_into()
        .map_err(|_| tls_err())?;
    Ok(u16::from_be_bytes(bytes))
}

fn advance(start: usize, len: usize, limit: usize) -> Result<usize, EgressError> {
    let end = start.checked_add(len).ok_or_else(tls_err)?;
    if end > limit {
        return Err(tls_err());
    }
    Ok(end)
}

fn tls_err() -> EgressError {
    EgressError::Tls("malformed TLS ClientHello".into())
}
