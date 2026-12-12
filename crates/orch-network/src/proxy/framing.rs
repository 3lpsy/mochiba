use crate::NetworkError;
use std::collections::BTreeMap;
use tokio::io::{AsyncRead, AsyncReadExt};

pub(super) struct Request {
    pub method: String,
    pub target: String,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

// One request per connection. Ambiguous framing and protocol upgrades fail closed.
pub(super) async fn read_request(
    stream: &mut (impl AsyncRead + Unpin),
) -> Result<Request, NetworkError> {
    let mut buffer = Vec::new();
    let header_end = loop {
        if let Some(index) = buffer.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
            break index + 4;
        }
        if buffer.len() >= 16_384 {
            return Err(NetworkError::Capacity);
        }
        let mut chunk = [0; 1024];
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            return Err(NetworkError::Invalid("incomplete HTTP header".into()));
        }
        buffer.extend_from_slice(&chunk[..read]);
    };
    if header_end > 16_384 {
        return Err(NetworkError::Capacity);
    }
    let (method, target, headers) = parse_headers(&buffer[..header_end])?;
    let length = headers.get("content-length").map_or(Ok(0_usize), |value| {
        if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(NetworkError::Invalid("invalid content length".into()));
        }
        value.parse().map_err(|_| NetworkError::Capacity)
    })?;
    if length > 1024 * 1024 || (method == "CONNECT" && length != 0) {
        return Err(NetworkError::Capacity);
    }
    if buffer.len() > header_end + length {
        return Err(NetworkError::Invalid(
            "pipelined requests are unsupported".into(),
        ));
    }
    let mut body = buffer.split_off(header_end);
    let read = body.len();
    body.resize(length, 0);
    stream.read_exact(&mut body[read..]).await?;
    Ok(Request {
        method,
        target,
        headers,
        body,
    })
}

fn parse_headers(bytes: &[u8]) -> Result<(String, String, BTreeMap<String, String>), NetworkError> {
    let mut raw_headers = [httparse::EMPTY_HEADER; 64];
    let mut parsed = httparse::Request::new(&mut raw_headers);
    if !parsed
        .parse(bytes)
        .map_err(|_| NetworkError::Invalid("malformed HTTP request".into()))?
        .is_complete()
        || parsed.version != Some(1)
    {
        return Err(NetworkError::Invalid("HTTP/1.1 required".into()));
    }
    let mut headers = BTreeMap::new();
    for header in parsed.headers {
        let name = header.name.to_ascii_lowercase();
        if matches!(name.as_str(), "transfer-encoding" | "upgrade" | "expect") {
            return Err(NetworkError::Invalid("unsupported HTTP framing".into()));
        }
        let value = std::str::from_utf8(header.value)
            .map_err(|_| NetworkError::Invalid("invalid HTTP header".into()))?
            .to_owned();
        if headers.insert(name, value).is_some() {
            return Err(NetworkError::Invalid("duplicate HTTP header".into()));
        }
    }
    Ok((
        parsed.method.ok_or(NetworkError::Denied)?.to_owned(),
        parsed.path.ok_or(NetworkError::Denied)?.to_owned(),
        headers,
    ))
}
