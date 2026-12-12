use std::fmt::Write as _;
use std::net::IpAddr;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use zeroize::Zeroizing;

use super::upstream_proxy::{BoxedUpstreamIo, format_authority};
use crate::EgressError;

const UPSTREAM_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);

pub(super) async fn perform_http_connect(
    stream: &mut BoxedUpstreamIo,
    target_host: &str,
    target_port: u16,
    auth: Option<&str>,
) -> Result<(), EgressError> {
    tokio::time::timeout(
        UPSTREAM_HANDSHAKE_TIMEOUT,
        perform_http_connect_inner(stream, target_host, target_port, auth),
    )
    .await
    .map_err(|_| EgressError::Upstream("upstream HTTP proxy CONNECT timed out".into()))?
}

async fn perform_http_connect_inner(
    stream: &mut BoxedUpstreamIo,
    target_host: &str,
    target_port: u16,
    auth: Option<&str>,
) -> Result<(), EgressError> {
    let authority = format_authority(target_host, target_port);
    let mut req = Zeroizing::new(format!(
        "CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n"
    ));
    if let Some(raw_auth) = auth {
        let encoded = Zeroizing::new(STANDARD.encode(raw_auth.as_bytes()));
        let _ = write!(req, "Proxy-Authorization: Basic {}\r\n", encoded.as_str());
    }
    req.push_str("\r\n");
    stream
        .write_all(req.as_bytes())
        .await
        .map_err(|err| EgressError::Upstream(format!("proxy CONNECT write failed: {err}")))?;
    stream
        .flush()
        .await
        .map_err(|err| EgressError::Upstream(format!("proxy CONNECT flush failed: {err}")))?;

    let mut resp = Vec::with_capacity(512);
    let mut byte = [0_u8; 1];
    while !resp.ends_with(b"\r\n\r\n") {
        if resp.len() >= 16_384 {
            return Err(EgressError::Upstream(
                "upstream proxy CONNECT response too large".into(),
            ));
        }
        stream
            .read_exact(&mut byte)
            .await
            .map_err(|err| EgressError::Upstream(format!("proxy CONNECT read failed: {err}")))?;
        resp.push(byte[0]);
    }
    let first_line = std::str::from_utf8(&resp)
        .unwrap_or("")
        .lines()
        .next()
        .unwrap_or("");
    let status = first_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    if !(200..300).contains(&status) {
        return Err(EgressError::Upstream(format!(
            "upstream HTTP proxy rejected CONNECT with status {status}"
        )));
    }
    Ok(())
}

pub(super) async fn perform_socks5_connect(
    stream: &mut BoxedUpstreamIo,
    target_host: &str,
    target_port: u16,
    auth: Option<&str>,
) -> Result<(), EgressError> {
    tokio::time::timeout(
        UPSTREAM_HANDSHAKE_TIMEOUT,
        perform_socks5_connect_inner(stream, target_host, target_port, auth),
    )
    .await
    .map_err(|_| EgressError::Upstream("upstream SOCKS5 connect timed out".into()))?
}

#[allow(clippy::too_many_lines)]
async fn perform_socks5_connect_inner(
    stream: &mut BoxedUpstreamIo,
    target_host: &str,
    target_port: u16,
    auth: Option<&str>,
) -> Result<(), EgressError> {
    let greeting: &[u8] = if auth.is_some() {
        &[0x05, 0x02, 0x00, 0x02]
    } else {
        &[0x05, 0x01, 0x00]
    };
    stream
        .write_all(greeting)
        .await
        .map_err(|err| EgressError::Upstream(format!("SOCKS5 greeting failed: {err}")))?;
    let mut method_resp = [0_u8; 2];
    stream
        .read_exact(&mut method_resp)
        .await
        .map_err(|err| EgressError::Upstream(format!("SOCKS5 method reply failed: {err}")))?;
    if method_resp[0] != 0x05 {
        return Err(EgressError::Upstream(
            "invalid SOCKS5 server version".into(),
        ));
    }
    match method_resp[1] {
        0x00 => {}
        0x02 => {
            let raw = auth.ok_or_else(|| {
                EgressError::SecretUnavailable("SOCKS5 proxy requires credentials".into())
            })?;
            let (user, pass) = raw.split_once(':').unwrap_or((raw, ""));
            if user.len() > 255 || pass.len() > 255 {
                return Err(EgressError::InvalidRequest(
                    "SOCKS5 credentials too long".into(),
                ));
            }
            let mut pkt = Zeroizing::new(Vec::with_capacity(3 + user.len() + pass.len()));
            pkt.push(0x01);
            pkt.push(u8::try_from(user.len()).unwrap_or(255));
            pkt.extend_from_slice(user.as_bytes());
            pkt.push(u8::try_from(pass.len()).unwrap_or(255));
            pkt.extend_from_slice(pass.as_bytes());
            stream
                .write_all(&pkt)
                .await
                .map_err(|err| EgressError::Upstream(format!("SOCKS5 auth write failed: {err}")))?;
            let mut auth_resp = [0_u8; 2];
            stream
                .read_exact(&mut auth_resp)
                .await
                .map_err(|err| EgressError::Upstream(format!("SOCKS5 auth read failed: {err}")))?;
            if auth_resp[1] != 0x00 {
                return Err(EgressError::Upstream(
                    "SOCKS5 authentication rejected".into(),
                ));
            }
        }
        _ => {
            return Err(EgressError::Upstream(
                "SOCKS5 proxy offered no acceptable auth method".into(),
            ));
        }
    }

    let mut req = Vec::with_capacity(8 + target_host.len());
    req.extend_from_slice(&[0x05, 0x01, 0x00]);
    if let Ok(ip) = target_host.parse::<IpAddr>() {
        match ip {
            IpAddr::V4(v4) => {
                req.push(0x01);
                req.extend_from_slice(&v4.octets());
            }
            IpAddr::V6(v6) => {
                req.push(0x04);
                req.extend_from_slice(&v6.octets());
            }
        }
    } else {
        let len = u8::try_from(target_host.len())
            .map_err(|_| EgressError::InvalidRequest("target host too long for SOCKS5".into()))?;
        req.push(0x03);
        req.push(len);
        req.extend_from_slice(target_host.as_bytes());
    }
    req.extend_from_slice(&target_port.to_be_bytes());
    stream
        .write_all(&req)
        .await
        .map_err(|err| EgressError::Upstream(format!("SOCKS5 connect write failed: {err}")))?;

    let mut hdr = [0_u8; 4];
    stream
        .read_exact(&mut hdr)
        .await
        .map_err(|err| EgressError::Upstream(format!("SOCKS5 connect reply failed: {err}")))?;
    if hdr[0] != 0x05 || hdr[1] != 0x00 {
        return Err(EgressError::Upstream(format!(
            "SOCKS5 proxy rejected CONNECT with code {}",
            hdr[1]
        )));
    }
    let addr_len = match hdr[3] {
        0x01 => 4,
        0x04 => 16,
        0x03 => {
            let mut l = [0_u8; 1];
            stream.read_exact(&mut l).await.map_err(|err| {
                EgressError::Upstream(format!("SOCKS5 domain len read failed: {err}"))
            })?;
            usize::from(l[0])
        }
        _ => return Err(EgressError::Upstream("invalid SOCKS5 ATYP".into())),
    };
    let mut skip = vec![0_u8; addr_len + 2];
    stream
        .read_exact(&mut skip)
        .await
        .map_err(|err| EgressError::Upstream(format!("SOCKS5 addr skip failed: {err}")))?;
    Ok(())
}
