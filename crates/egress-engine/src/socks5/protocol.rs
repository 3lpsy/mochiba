use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use subtle::ConstantTimeEq;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::EgressError;

const SOCKS5_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);

pub const SOCKS_VERSION: u8 = 0x05;
pub const AUTH_NO_AUTH: u8 = 0x00;
pub const AUTH_USER_PASS: u8 = 0x02;
pub const AUTH_NO_ACCEPTABLE: u8 = 0xff;
pub const CMD_CONNECT: u8 = 0x01;
pub const REP_SUCCEEDED: u8 = 0x00;
pub const REP_NOT_ALLOWED: u8 = 0x02;
pub const REP_HOST_UNREACHABLE: u8 = 0x04;
pub const REP_CMD_NOT_SUPPORTED: u8 = 0x07;

/// Parsed RFC 1928 SOCKS5 CONNECT target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Socks5Request {
    pub host: String,
    pub port: u16,
}

/// Negotiates RFC 1928 method + optional RFC 1929 user/pass auth, then reads CONNECT target.
pub async fn handshake_socks5<S>(
    stream: &mut S,
    expected_user_pass: Option<(&str, &str)>,
) -> Result<Socks5Request, EgressError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    tokio::time::timeout(
        SOCKS5_HANDSHAKE_TIMEOUT,
        handshake_socks5_inner(stream, expected_user_pass),
    )
    .await
    .map_err(|_| EgressError::InvalidRequest("SOCKS5 handshake timed out".into()))?
}

async fn handshake_socks5_inner<S>(
    stream: &mut S,
    expected_user_pass: Option<(&str, &str)>,
) -> Result<Socks5Request, EgressError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut ver_nmethods = [0_u8; 2];
    stream.read_exact(&mut ver_nmethods).await?;
    if ver_nmethods[0] != SOCKS_VERSION || ver_nmethods[1] == 0 {
        return Err(EgressError::InvalidRequest(
            "invalid SOCKS5 greeting".into(),
        ));
    }
    let mut methods = vec![0_u8; usize::from(ver_nmethods[1])];
    stream.read_exact(&mut methods).await?;

    if let Some((expected_user, expected_pass)) = expected_user_pass {
        if !methods.contains(&AUTH_USER_PASS) {
            let _ = stream.write_all(&[SOCKS_VERSION, AUTH_NO_ACCEPTABLE]).await;
            return Err(EgressError::Denied(
                "SOCKS5 client did not offer username/password auth".into(),
            ));
        }
        stream.write_all(&[SOCKS_VERSION, AUTH_USER_PASS]).await?;
        let mut sub_hdr = [0_u8; 2];
        stream.read_exact(&mut sub_hdr).await?;
        if sub_hdr[0] != 0x01 {
            let _ = stream.write_all(&[0x01, 0x01]).await;
            return Err(EgressError::Denied("invalid RFC 1929 auth version".into()));
        }
        let mut user = vec![0_u8; usize::from(sub_hdr[1])];
        stream.read_exact(&mut user).await?;
        let mut pass_len = [0_u8; 1];
        stream.read_exact(&mut pass_len).await?;
        let mut pass = vec![0_u8; usize::from(pass_len[0])];
        stream.read_exact(&mut pass).await?;

        let ok = bool::from(user.as_slice().ct_eq(expected_user.as_bytes()))
            & bool::from(pass.as_slice().ct_eq(expected_pass.as_bytes()));
        if !ok {
            let _ = stream.write_all(&[0x01, 0x01]).await;
            return Err(EgressError::Denied("SOCKS5 authentication failed".into()));
        }
        stream.write_all(&[0x01, 0x00]).await?;
    } else {
        if !methods.contains(&AUTH_NO_AUTH) {
            let _ = stream.write_all(&[SOCKS_VERSION, AUTH_NO_ACCEPTABLE]).await;
            return Err(EgressError::Denied("SOCKS5 no-auth not offered".into()));
        }
        stream.write_all(&[SOCKS_VERSION, AUTH_NO_AUTH]).await?;
    }

    let mut req_hdr = [0_u8; 4];
    stream.read_exact(&mut req_hdr).await?;
    if req_hdr[0] != SOCKS_VERSION || req_hdr[2] != 0x00 {
        return Err(EgressError::InvalidRequest(
            "malformed SOCKS5 request".into(),
        ));
    }
    if req_hdr[1] != CMD_CONNECT {
        let _ = write_socks5_reply(stream, REP_CMD_NOT_SUPPORTED).await;
        return Err(EgressError::Denied(
            "only SOCKS5 CONNECT command is supported".into(),
        ));
    }

    let host = match req_hdr[3] {
        0x01 => {
            let mut b = [0_u8; 4];
            stream.read_exact(&mut b).await?;
            IpAddr::V4(Ipv4Addr::from(b)).to_string()
        }
        0x04 => {
            let mut b = [0_u8; 16];
            stream.read_exact(&mut b).await?;
            IpAddr::V6(Ipv6Addr::from(b)).to_string()
        }
        0x03 => {
            let mut len = [0_u8; 1];
            stream.read_exact(&mut len).await?;
            if len[0] == 0 {
                return Err(EgressError::InvalidRequest("empty SOCKS5 domain".into()));
            }
            let mut domain = vec![0_u8; usize::from(len[0])];
            stream.read_exact(&mut domain).await?;
            String::from_utf8(domain)
                .map_err(|_| EgressError::InvalidRequest("non-UTF8 SOCKS5 domain".into()))?
                .to_ascii_lowercase()
        }
        _ => {
            let _ = write_socks5_reply(stream, REP_CMD_NOT_SUPPORTED).await;
            return Err(EgressError::InvalidRequest(
                "unsupported SOCKS5 ATYP".into(),
            ));
        }
    };
    let mut port_bytes = [0_u8; 2];
    stream.read_exact(&mut port_bytes).await?;
    let port = u16::from_be_bytes(port_bytes);
    if port == 0 {
        let _ = write_socks5_reply(stream, REP_NOT_ALLOWED).await;
        return Err(EgressError::Denied("SOCKS5 port must be nonzero".into()));
    }
    Ok(Socks5Request { host, port })
}

pub async fn write_socks5_reply<S: AsyncWrite + Unpin>(
    stream: &mut S,
    reply_code: u8,
) -> Result<(), EgressError> {
    let reply = [SOCKS_VERSION, reply_code, 0x00, 0x01, 0, 0, 0, 0, 0, 0];
    stream.write_all(&reply).await?;
    stream.flush().await?;
    Ok(())
}
