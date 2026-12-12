//! Per-listener accept loops and HTTP proxy framing for the Tier 2 local tunnel forwarder.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use subtle::ConstantTimeEq;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UnixListener};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::client::{StreamMap, open_mux_stream};
use super::client_socks::authenticate_local_socks5;
use crate::local_listeners::remove_socket_safely;
use crate::{EgressError, TunnelFrame, TunnelProtocol};

const HTTP_HEAD_TIMEOUT: Duration = Duration::from_secs(15);

#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_http_forwarder_loop(
    listener: TcpListener,
    session_id: String,
    proxy_auth_token: String,
    outgoing: mpsc::Sender<TunnelFrame>,
    streams: StreamMap,
    next_id: Arc<AtomicU64>,
    cancel: CancellationToken,
) {
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = (tokio::select! {
                () = cancel.cancelled() => break,
                res = listener.accept() => res,
            }) else {
                break;
            };
            let (session_id, auth, outgoing, streams, next_id, conn_cancel) = (
                session_id.clone(),
                proxy_auth_token.clone(),
                outgoing.clone(),
                Arc::clone(&streams),
                Arc::clone(&next_id),
                cancel.clone(),
            );
            tokio::spawn(async move {
                tokio::select! {
                    () = conn_cancel.cancelled() => {}
                    _ = handle_http_client(stream, session_id, auth, outgoing, streams, next_id) => {}
                }
            });
        }
    });
}

async fn handle_http_client(
    mut client: TcpStream,
    session_id: String,
    proxy_auth_token: String,
    outgoing: mpsc::Sender<TunnelFrame>,
    streams: StreamMap,
    next_id: Arc<AtomicU64>,
) -> Result<(), EgressError> {
    let (head, end) = tokio::time::timeout(HTTP_HEAD_TIMEOUT, read_proxy_head(&mut client))
        .await
        .map_err(|_| EgressError::InvalidRequest("proxy header timed out".into()))??;
    if end == 0 {
        return Ok(());
    }
    let mut hdrs = [httparse::EMPTY_HEADER; 64];
    let mut req = httparse::Request::new(&mut hdrs);
    let _ = req
        .parse(&head[..end])
        .map_err(|_| EgressError::InvalidRequest("invalid proxy HTTP request".into()))?;

    if !proxy_auth_token.is_empty() && !is_basic_auth_valid(req.headers, &proxy_auth_token) {
        let _ = client
            .write_all(
                b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"mochiba\"\r\nContent-Length: 0\r\n\r\n",
            )
            .await;
        return Ok(());
    }

    let method = req.method.unwrap_or("");
    let raw_target = req.path.unwrap_or("");
    let (protocol, target_host, target_port, initial_payload) =
        if method.eq_ignore_ascii_case("CONNECT") {
            let Some((h, p)) = parse_authority(raw_target) else {
                let _ = client
                    .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n")
                    .await;
                return Ok(());
            };
            (TunnelProtocol::HttpConnect, h, p, head[end..].to_vec())
        } else {
            let Ok(uri) = raw_target.parse::<http::Uri>() else {
                let _ = client
                    .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n")
                    .await;
                return Ok(());
            };
            let h = uri.host().unwrap_or("").to_ascii_lowercase();
            let p = uri.port_u16().unwrap_or(80);
            (TunnelProtocol::PlainHttp, h, p, head)
        };

    let (sid, mut tunnel_io) = open_mux_stream(
        &session_id,
        protocol,
        target_host,
        target_port,
        &outgoing,
        &streams,
        &next_id,
    )
    .await?;
    if !initial_payload.is_empty() {
        let _ = tunnel_io.write_all(&initial_payload).await;
    }
    let _ = tokio::io::copy_bidirectional(&mut client, &mut tunnel_io).await;
    streams.lock().await.remove(&sid);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_socks5_forwarder_loop(
    listener: TcpListener,
    session_id: String,
    proxy_auth_token: String,
    outgoing: mpsc::Sender<TunnelFrame>,
    streams: StreamMap,
    next_id: Arc<AtomicU64>,
    cancel: CancellationToken,
) {
    tokio::spawn(async move {
        loop {
            let Ok((mut client, _)) = (tokio::select! {
                () = cancel.cancelled() => break,
                res = listener.accept() => res,
            }) else {
                break;
            };
            let (session_id, auth, outgoing, streams, next_id, conn_cancel) = (
                session_id.clone(),
                proxy_auth_token.clone(),
                outgoing.clone(),
                Arc::clone(&streams),
                Arc::clone(&next_id),
                cancel.clone(),
            );
            tokio::spawn(async move {
                let fut = async {
                    let authenticated = !auth.is_empty();
                    if authenticated && authenticate_local_socks5(&mut client, &auth).await.is_err()
                    {
                        return;
                    }
                    let Ok((sid, mut tunnel_io)) = open_mux_stream(
                        &session_id,
                        TunnelProtocol::Socks5,
                        String::new(),
                        0,
                        &outgoing,
                        &streams,
                        &next_id,
                    )
                    .await
                    else {
                        return;
                    };
                    if authenticated {
                        // Replay synthetic no-auth SOCKS5 greeting to mTLS-authenticated Gatehouse.
                        let mut reply = [0_u8; 2];
                        if tunnel_io.write_all(&[0x05, 0x01, 0x00]).await.is_err()
                            || tunnel_io.read_exact(&mut reply).await.is_err()
                            || reply != [0x05, 0x00]
                        {
                            streams.lock().await.remove(&sid);
                            return;
                        }
                    }
                    let _ = tokio::io::copy_bidirectional(&mut client, &mut tunnel_io).await;
                    streams.lock().await.remove(&sid);
                };
                tokio::select! {
                    () = conn_cancel.cancelled() => {}
                    () = fut => {}
                }
            });
        }
    });
}

#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_raw_tcp_forwarder_loop(
    listener: TcpListener,
    target_host: String,
    target_port: u16,
    session_id: String,
    outgoing: mpsc::Sender<TunnelFrame>,
    streams: StreamMap,
    next_id: Arc<AtomicU64>,
    cancel: CancellationToken,
) {
    tokio::spawn(async move {
        loop {
            let Ok((mut client, _)) = (tokio::select! {
                () = cancel.cancelled() => break,
                res = listener.accept() => res,
            }) else {
                break;
            };
            let (session_id, target_host, outgoing, streams, next_id, conn_cancel) = (
                session_id.clone(),
                target_host.clone(),
                outgoing.clone(),
                Arc::clone(&streams),
                Arc::clone(&next_id),
                cancel.clone(),
            );
            tokio::spawn(async move {
                let fut = async {
                    if let Ok((sid, mut tunnel_io)) = open_mux_stream(
                        &session_id,
                        TunnelProtocol::TcpTunnel,
                        target_host,
                        target_port,
                        &outgoing,
                        &streams,
                        &next_id,
                    )
                    .await
                    {
                        let _ = tokio::io::copy_bidirectional(&mut client, &mut tunnel_io).await;
                        streams.lock().await.remove(&sid);
                    }
                };
                tokio::select! {
                    () = conn_cancel.cancelled() => {}
                    () = fut => {}
                }
            });
        }
    });
}

pub(super) fn spawn_unix_agent_forwarder_loop(
    listener: UnixListener,
    sock_path: PathBuf,
    session_id: String,
    outgoing: mpsc::Sender<TunnelFrame>,
    streams: StreamMap,
    next_id: Arc<AtomicU64>,
    cancel: CancellationToken,
) {
    tokio::spawn(async move {
        loop {
            let Ok((mut client, _)) = (tokio::select! {
                () = cancel.cancelled() => break,
                res = listener.accept() => res,
            }) else {
                break;
            };
            let (session_id, outgoing, streams, next_id, conn_cancel) = (
                session_id.clone(),
                outgoing.clone(),
                Arc::clone(&streams),
                Arc::clone(&next_id),
                cancel.clone(),
            );
            tokio::spawn(async move {
                let fut = async {
                    if let Ok((sid, mut tunnel_io)) = open_mux_stream(
                        &session_id,
                        TunnelProtocol::SshAgent,
                        String::new(),
                        0,
                        &outgoing,
                        &streams,
                        &next_id,
                    )
                    .await
                    {
                        let _ = tokio::io::copy_bidirectional(&mut client, &mut tunnel_io).await;
                        streams.lock().await.remove(&sid);
                    }
                };
                tokio::select! {
                    () = conn_cancel.cancelled() => {}
                    () = fut => {}
                }
            });
        }
        remove_socket_safely(&sock_path);
    });
}

async fn read_proxy_head(client: &mut TcpStream) -> Result<(Vec<u8>, usize), EgressError> {
    let mut head = Vec::with_capacity(512);
    let mut tmp = [0_u8; 1024];
    loop {
        if let Some(pos) = head.windows(4).position(|w| w == b"\r\n\r\n") {
            return Ok((head, pos + 4));
        }
        if head.len() >= 32 * 1024 {
            return Err(EgressError::InvalidRequest("proxy header too large".into()));
        }
        let n = client.read(&mut tmp).await?;
        if n == 0 {
            return Ok((head, 0));
        }
        head.extend_from_slice(&tmp[..n]);
    }
}

fn is_basic_auth_valid(headers: &[httparse::Header<'_>], expected_token: &str) -> bool {
    let expected = format!("Basic {}", STANDARD.encode(expected_token.as_bytes()));
    headers.iter().any(|h| {
        h.name.eq_ignore_ascii_case("proxy-authorization")
            && bool::from(
                std::str::from_utf8(h.value)
                    .unwrap_or("")
                    .trim()
                    .as_bytes()
                    .ct_eq(expected.as_bytes()),
            )
    })
}

fn parse_authority(raw: &str) -> Option<(String, u16)> {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix('[') {
        let (ip, after) = rest.split_once(']')?;
        let port = after.strip_prefix(':')?.parse::<u16>().ok()?;
        (port > 0).then(|| (ip.to_ascii_lowercase(), port))
    } else {
        let (host, p) = trimmed.rsplit_once(':')?;
        let port = p.parse::<u16>().ok()?;
        (!host.is_empty() && port > 0).then(|| (host.to_ascii_lowercase(), port))
    }
}
