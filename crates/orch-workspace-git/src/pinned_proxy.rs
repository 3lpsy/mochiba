use crate::{GitError, Repository};
use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
};

const MAX_CONNECT_HEADER_BYTES: usize = 4096;
const CONNECT_READ_TIMEOUT: Duration = Duration::from_secs(5);

/// Loopback HTTP CONNECT proxy that tunnels a single HTTPS origin directly to pre-validated socket addresses.
pub(crate) struct PinnedHttpsProxy {
    port: u16,
    task: JoinHandle<()>,
}

impl PinnedHttpsProxy {
    pub(crate) async fn start(
        repository: &Repository,
        addrs: Vec<SocketAddr>,
    ) -> Result<Self, GitError> {
        if repository.url.scheme() != "https" || addrs.is_empty() {
            return Err(GitError::OriginDenied);
        }
        let host = repository
            .url
            .host_str()
            .ok_or(GitError::OriginDenied)?
            .trim_end_matches('.')
            .to_ascii_lowercase();
        let port = repository.url.port_or_known_default().unwrap_or(443);
        let expected_authority = Arc::new(format!("{host}:{port}"));
        let pinned_addrs = Arc::new(addrs);
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let local_port = listener.local_addr()?.port();
        let task = tokio::spawn(async move {
            loop {
                let Ok((client, _)) = listener.accept().await else {
                    break;
                };
                let authority = Arc::clone(&expected_authority);
                let targets = Arc::clone(&pinned_addrs);
                tokio::spawn(async move {
                    let _ = handle_connect(client, &authority, &targets).await;
                });
            }
        });
        Ok(Self {
            port: local_port,
            task,
        })
    }

    pub(crate) fn proxy_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

impl Drop for PinnedHttpsProxy {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn handle_connect(
    mut client: TcpStream,
    expected_authority: &str,
    pinned_addrs: &[SocketAddr],
) -> std::io::Result<()> {
    let mut buf = Vec::with_capacity(512);
    let mut chunk = [0u8; 512];
    let read_result = tokio::time::timeout(CONNECT_READ_TIMEOUT, async {
        loop {
            let n = client.read(&mut chunk).await?;
            if n == 0 {
                return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof));
            }
            buf.extend_from_slice(&chunk[..n]);
            if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                return Ok(());
            }
            if buf.len() > MAX_CONNECT_HEADER_BYTES {
                return Err(std::io::Error::from(std::io::ErrorKind::InvalidData));
            }
        }
    })
    .await;
    if read_result.is_err() || read_result.unwrap().is_err() {
        let _ = client.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n").await;
        return Ok(());
    }
    let Some(authority) = parse_connect_authority(&buf) else {
        let _ = client
            .write_all(b"HTTP/1.1 405 Method Not Allowed\r\n\r\n")
            .await;
        return Ok(());
    };
    if !is_authority_match(&authority, expected_authority) {
        let _ = client.write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n").await;
        return Ok(());
    }
    let Ok(mut upstream) = TcpStream::connect(pinned_addrs).await else {
        let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n").await;
        return Ok(());
    };
    client
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .await?;
    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
    Ok(())
}

fn parse_connect_authority(buf: &[u8]) -> Option<String> {
    let header_end = buf.windows(2).position(|w| w == b"\r\n")?;
    let line = std::str::from_utf8(&buf[..header_end]).ok()?;
    let mut parts = line.split_ascii_whitespace();
    let method = parts.next()?;
    let authority = parts.next()?;
    let version = parts.next()?;
    if method != "CONNECT" || !version.starts_with("HTTP/1.") || parts.next().is_some() {
        return None;
    }
    Some(authority.to_ascii_lowercase())
}

fn is_authority_match(actual: &str, expected: &str) -> bool {
    let normalize = |raw: &str| {
        if let Some((host, port)) = raw.rsplit_once(':') {
            format!("{}:{port}", host.trim_end_matches('.'))
        } else {
            raw.to_owned()
        }
    };
    normalize(actual) == normalize(expected)
}
