use crate::NetworkError;
use std::net::IpAddr;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};

const MAX_CLIENT_HELLO_BYTES: usize = 16_384;
const CLIENT_HELLO_TIMEOUT: Duration = Duration::from_secs(5);
const TLS_HANDSHAKE_RECORD: u8 = 0x16;
const TLS_MAJOR_VERSION: u8 = 0x03;
const TLS_CLIENT_HELLO: u8 = 0x01;
const TLS_EXT_SERVER_NAME: u16 = 0x0000;
const SNI_HOST_NAME: u8 = 0x00;

/// Buffers a complete TLS `ClientHello` (including multi-record ML-KEM/Kyber) and validates SNI.
pub(super) async fn read_and_verify_client_hello(
    stream: &mut (impl AsyncRead + Unpin),
    expected_host: &str,
) -> Result<Vec<u8>, NetworkError> {
    let read_result = tokio::time::timeout(CLIENT_HELLO_TIMEOUT, read_client_hello(stream))
        .await
        .map_err(|_| NetworkError::Timeout)??;
    let sni = parse_sni(&read_result.hello_body)?;
    ensure_sni_matches(expected_host, sni.as_deref())?;
    Ok(read_result.raw_records)
}

pub(super) fn ensure_sni_matches(
    expected_host: &str,
    sni: Option<&str>,
) -> Result<(), NetworkError> {
    if expected_host.parse::<IpAddr>().is_ok() {
        if sni.is_some() {
            return Err(NetworkError::Denied);
        }
        return Ok(());
    }
    match sni {
        Some(value) if value.eq_ignore_ascii_case(expected_host) => Ok(()),
        _ => Err(NetworkError::Denied),
    }
}

struct ClientHelloBuffer {
    raw_records: Vec<u8>,
    hello_body: Vec<u8>,
}

async fn read_client_hello(
    stream: &mut (impl AsyncRead + Unpin),
) -> Result<ClientHelloBuffer, NetworkError> {
    let mut raw_records = Vec::with_capacity(1024);
    let mut handshake = Vec::with_capacity(1024);
    let mut expected_handshake_len: Option<usize> = None;

    loop {
        let mut header = [0_u8; 5];
        stream
            .read_exact(&mut header)
            .await
            .map_err(|_| NetworkError::Denied)?;
        if header[0] != TLS_HANDSHAKE_RECORD || header[1] != TLS_MAJOR_VERSION {
            return Err(NetworkError::Denied);
        }
        let record_len = usize::from(u16::from_be_bytes([header[3], header[4]]));
        if record_len == 0 || raw_records.len() + 5 + record_len > MAX_CLIENT_HELLO_BYTES {
            return Err(NetworkError::Denied);
        }
        let start = raw_records.len();
        raw_records.extend_from_slice(&header);
        raw_records.resize(start + 5 + record_len, 0);
        stream
            .read_exact(&mut raw_records[start + 5..])
            .await
            .map_err(|_| NetworkError::Denied)?;
        handshake.extend_from_slice(&raw_records[start + 5..]);

        if expected_handshake_len.is_none() && handshake.len() >= 4 {
            if handshake[0] != TLS_CLIENT_HELLO {
                return Err(NetworkError::Denied);
            }
            let body_len = (usize::from(handshake[1]) << 16)
                | (usize::from(handshake[2]) << 8)
                | usize::from(handshake[3]);
            let total = body_len.checked_add(4).ok_or(NetworkError::Denied)?;
            if total > MAX_CLIENT_HELLO_BYTES {
                return Err(NetworkError::Denied);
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

fn parse_sni(body: &[u8]) -> Result<Option<String>, NetworkError> {
    // ClientHello: 2B legacy_version + 32B random
    let mut cursor = 34;
    if body.len() < cursor {
        return Err(NetworkError::Denied);
    }
    // session_id: 1B length + data
    let session_len = usize::from(*body.get(cursor).ok_or(NetworkError::Denied)?);
    cursor = advance(cursor + 1, session_len, body.len())?;
    // cipher_suites: 2B length + data
    let suites_len = usize::from(read_u16(body, cursor)?);
    cursor = advance(cursor + 2, suites_len, body.len())?;
    // compression_methods: 1B length + data
    let comp_len = usize::from(*body.get(cursor).ok_or(NetworkError::Denied)?);
    cursor = advance(cursor + 1, comp_len, body.len())?;

    if cursor == body.len() {
        return Ok(None);
    }
    let ext_total = usize::from(read_u16(body, cursor)?);
    cursor += 2;
    let ext_end = advance(cursor, ext_total, body.len())?;
    if ext_end != body.len() {
        return Err(NetworkError::Denied);
    }

    let mut found_sni = None;
    while cursor < ext_end {
        let ext_type = read_u16(body, cursor)?;
        let ext_len = usize::from(read_u16(body, cursor + 2)?);
        let data_start = cursor + 4;
        let data_end = advance(data_start, ext_len, ext_end)?;
        if ext_type == TLS_EXT_SERVER_NAME {
            if found_sni.is_some() {
                return Err(NetworkError::Denied);
            }
            found_sni = Some(parse_server_name_extension(&body[data_start..data_end])?);
        }
        cursor = data_end;
    }
    Ok(found_sni)
}

fn parse_server_name_extension(data: &[u8]) -> Result<String, NetworkError> {
    let list_len = usize::from(read_u16(data, 0)?);
    if list_len + 2 != data.len() {
        return Err(NetworkError::Denied);
    }
    let mut cursor = 2;
    let mut host = None;
    while cursor < data.len() {
        let name_type = *data.get(cursor).ok_or(NetworkError::Denied)?;
        let name_len = usize::from(read_u16(data, cursor + 1)?);
        let start = cursor + 3;
        let end = advance(start, name_len, data.len())?;
        if name_type == SNI_HOST_NAME {
            if host.is_some() || name_len == 0 || name_len > 253 {
                return Err(NetworkError::Denied);
            }
            let text = std::str::from_utf8(&data[start..end]).map_err(|_| NetworkError::Denied)?;
            if !text.is_ascii() {
                return Err(NetworkError::Denied);
            }
            host = Some(text.to_ascii_lowercase());
        }
        cursor = end;
    }
    host.ok_or(NetworkError::Denied)
}

fn read_u16(slice: &[u8], offset: usize) -> Result<u16, NetworkError> {
    let bytes: [u8; 2] = slice
        .get(offset..offset + 2)
        .ok_or(NetworkError::Denied)?
        .try_into()
        .map_err(|_| NetworkError::Denied)?;
    Ok(u16::from_be_bytes(bytes))
}

fn advance(start: usize, len: usize, limit: usize) -> Result<usize, NetworkError> {
    let end = start.checked_add(len).ok_or(NetworkError::Denied)?;
    if end > limit {
        return Err(NetworkError::Denied);
    }
    Ok(end)
}
