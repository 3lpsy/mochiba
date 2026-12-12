use subtle::ConstantTimeEq;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::EgressError;

const HANDSHAKE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// Authenticates a Tier 2 local SOCKS5 client via RFC 1929 before opening a tunnel stream.
pub(super) async fn authenticate_local_socks5(
    client: &mut TcpStream,
    expected_token: &str,
) -> Result<(), EgressError> {
    tokio::time::timeout(
        HANDSHAKE_TIMEOUT,
        authenticate_local_socks5_inner(client, expected_token),
    )
    .await
    .map_err(|_| EgressError::InvalidRequest("local SOCKS5 auth timed out".into()))?
}

async fn authenticate_local_socks5_inner(
    client: &mut TcpStream,
    expected_token: &str,
) -> Result<(), EgressError> {
    let mut ver_n = [0_u8; 2];
    client.read_exact(&mut ver_n).await?;
    if ver_n[0] != 0x05 || ver_n[1] == 0 {
        return Err(EgressError::InvalidRequest(
            "invalid SOCKS5 greeting".into(),
        ));
    }
    let mut methods = vec![0_u8; usize::from(ver_n[1])];
    client.read_exact(&mut methods).await?;
    if !methods.contains(&0x02) {
        let _ = client.write_all(&[0x05, 0xff]).await;
        return Err(EgressError::Denied(
            "SOCKS5 client must authenticate with username/password".into(),
        ));
    }
    client.write_all(&[0x05, 0x02]).await?;

    let mut hdr = [0_u8; 2];
    client.read_exact(&mut hdr).await?;
    if hdr[0] != 0x01 {
        let _ = client.write_all(&[0x01, 0x01]).await;
        return Err(EgressError::Denied("invalid RFC 1929 auth version".into()));
    }
    let mut user = vec![0_u8; usize::from(hdr[1])];
    client.read_exact(&mut user).await?;
    let mut plen = [0_u8; 1];
    client.read_exact(&mut plen).await?;
    let mut pass = vec![0_u8; usize::from(plen[0])];
    client.read_exact(&mut pass).await?;

    let (exp_user, exp_pass) = expected_token
        .split_once(':')
        .unwrap_or((expected_token, ""));
    let ok = bool::from(user.as_slice().ct_eq(exp_user.as_bytes()))
        & bool::from(pass.as_slice().ct_eq(exp_pass.as_bytes()));
    if !ok {
        let _ = client.write_all(&[0x01, 0x01]).await;
        return Err(EgressError::Denied("Tier 2 SOCKS5 auth failed".into()));
    }
    client.write_all(&[0x01, 0x00]).await?;
    client.flush().await?;
    Ok(())
}
