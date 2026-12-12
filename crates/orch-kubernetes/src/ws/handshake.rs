use std::net::SocketAddr;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use orch_runtime::RuntimeError;
use ring::digest::{SHA1_FOR_LEGACY_USE_ONLY, digest};
use rustls::ClientConfig;
use rustls::pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use url::{Host, Url};
use zeroize::Zeroizing;

use crate::manifests::CONTAINER_NAME;

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const MAX_HTTP_HEADER_BYTES: usize = 16_384;
pub(crate) const CHANNEL_STDIN: u8 = 0;
pub(crate) const CHANNEL_STDOUT: u8 = 1;
pub(crate) const CHANNEL_STDERR: u8 = 2;
pub(crate) const CHANNEL_ERROR: u8 = 3;
pub(crate) const CHANNEL_RESIZE: u8 = 4;
pub(crate) const CHANNEL_CLOSE: u8 = 255;

pub(crate) trait AsyncStream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> AsyncStream for T {}

pub(crate) struct AttachConnection {
    pub reader: ReadHalf<Box<dyn AsyncStream>>,
    pub writer: WriteHalf<Box<dyn AsyncStream>>,
    pub is_v5: bool,
    pub buffered: Vec<u8>,
}

pub(crate) enum AttachAttempt {
    Connected(AttachConnection),
    Unsupported,
    BadRequest,
}

enum UpgradeResult {
    Upgraded { is_v5: bool },
    Unsupported,
    BadRequest,
}

/// Connect to a Kubernetes pod WebSocket subresource with the given subprotocol header.
pub(crate) async fn connect_subresource(
    api_url: &Url,
    tls_config: Option<Arc<ClientConfig>>,
    path: &str,
    subprotocols: &str,
    bearer_token: &str,
) -> Result<AttachAttempt, RuntimeError> {
    let host = api_url
        .host()
        .ok_or_else(|| RuntimeError::invalid("kubernetes.api_url", "missing host"))?;
    let port = api_url
        .port_or_known_default()
        .ok_or_else(|| RuntimeError::invalid("kubernetes.api_url", "missing port"))?;
    let mut stream = open_stream(api_url.scheme() == "https", &host, port, tls_config).await?;

    let mut nonce = [0u8; 16];
    getrandom::fill(&mut nonce)
        .map_err(|_| RuntimeError::Backend("random generator failed for WebSocket key".into()))?;
    let key = STANDARD.encode(nonce);
    let host_header = format_host_header(&host, api_url.port());
    let request = Zeroizing::new(format!(
        "GET {path} HTTP/1.1\r\n\
         Host: {host_header}\r\n\
         Authorization: Bearer {bearer_token}\r\n\
         Connection: Upgrade\r\n\
         Upgrade: websocket\r\n\
         Sec-WebSocket-Key: {key}\r\n\
         Sec-WebSocket-Version: 13\r\n\
         Sec-WebSocket-Protocol: {subprotocols}\r\n\r\n"
    ));
    stream
        .write_all(request.as_bytes())
        .await
        .map_err(|error| RuntimeError::io("write Kubernetes attach upgrade", error))?;
    stream
        .flush()
        .await
        .map_err(|error| RuntimeError::io("flush Kubernetes attach upgrade", error))?;

    let (response_bytes, remaining) = read_http_head(&mut stream).await?;
    match ensure_upgrade_response(&response_bytes, &key)? {
        UpgradeResult::Upgraded { is_v5 } => {
            let (reader, writer) = tokio::io::split(stream);
            Ok(AttachAttempt::Connected(AttachConnection {
                reader,
                writer,
                is_v5,
                buffered: remaining,
            }))
        }
        UpgradeResult::Unsupported => Ok(AttachAttempt::Unsupported),
        UpgradeResult::BadRequest => Ok(AttachAttempt::BadRequest),
    }
}

/// Connect to the Kubernetes `pods/attach` WebSocket subresource (`v5.channel.k8s.io` / `v4`).
pub(crate) async fn connect_attach(
    api_url: &Url,
    tls_config: Option<Arc<ClientConfig>>,
    namespace: &str,
    pod_name: &str,
    bearer_token: &str,
) -> Result<AttachAttempt, RuntimeError> {
    let path = format!(
        "/api/v1/namespaces/{namespace}/pods/{pod_name}/attach?container={CONTAINER_NAME}&stdin=true&stdout=true&stderr=true&tty=false"
    );
    connect_subresource(
        api_url,
        tls_config,
        &path,
        "v5.channel.k8s.io, v4.channel.k8s.io",
        bearer_token,
    )
    .await
}

async fn open_stream(
    is_https: bool,
    host: &Host<&str>,
    port: u16,
    tls_config: Option<Arc<ClientConfig>>,
) -> Result<Box<dyn AsyncStream>, RuntimeError> {
    let tcp = match host {
        Host::Domain(domain) => TcpStream::connect((*domain, port)).await,
        Host::Ipv4(ip) => TcpStream::connect(SocketAddr::from((*ip, port))).await,
        Host::Ipv6(ip) => TcpStream::connect(SocketAddr::from((*ip, port))).await,
    }
    .map_err(|error| RuntimeError::io("connect Kubernetes attach stream", error))?;
    if !is_https {
        return Ok(Box::new(tcp));
    }
    let config = tls_config.ok_or_else(|| {
        RuntimeError::Backend("missing TLS configuration for HTTPS attach".into())
    })?;
    let server_name = match host {
        Host::Domain(domain) => ServerName::try_from((*domain).to_owned())
            .map_err(|_| RuntimeError::invalid("kubernetes.api_url", "invalid TLS host"))?,
        Host::Ipv4(ip) => ServerName::IpAddress((*ip).into()),
        Host::Ipv6(ip) => ServerName::IpAddress((*ip).into()),
    };
    let tls = TlsConnector::from(config)
        .connect(server_name, tcp)
        .await
        .map_err(|error| RuntimeError::io("TLS handshake for Kubernetes attach", error))?;
    Ok(Box::new(tls))
}

fn format_host_header(host: &Host<&str>, explicit_port: Option<u16>) -> String {
    let base = match host {
        Host::Domain(domain) => (*domain).to_owned(),
        Host::Ipv4(ip) => ip.to_string(),
        Host::Ipv6(ip) => format!("[{ip}]"),
    };
    match explicit_port {
        Some(port) => format!("{base}:{port}"),
        None => base,
    }
}

fn ensure_upgrade_response(
    response_bytes: &[u8],
    key: &str,
) -> Result<UpgradeResult, RuntimeError> {
    let mut headers = [httparse::EMPTY_HEADER; 32];
    let mut parsed = httparse::Response::new(&mut headers);
    let httparse::Status::Complete(_) = parsed.parse(response_bytes).map_err(|_| {
        RuntimeError::Backend("invalid Kubernetes attach handshake response".into())
    })?
    else {
        return Err(RuntimeError::Backend(
            "incomplete Kubernetes attach handshake response".into(),
        ));
    };
    match parsed.code {
        Some(101) => {}
        Some(400) => return Ok(UpgradeResult::BadRequest),
        Some(404 | 405 | 501) => return Ok(UpgradeResult::Unsupported),
        Some(code) => {
            return Err(RuntimeError::Backend(format!(
                "Kubernetes attach rejected with HTTP {code}"
            )));
        }
        None => {
            return Err(RuntimeError::Backend(
                "Kubernetes attach response missing status code".into(),
            ));
        }
    }
    let expected_accept = compute_accept(key);
    let mut accept_ok = false;
    let mut protocol = None;
    for header in parsed.headers.iter() {
        if header.name.eq_ignore_ascii_case("sec-websocket-accept") {
            accept_ok = header.value == expected_accept.as_bytes();
        } else if header.name.eq_ignore_ascii_case("sec-websocket-protocol") {
            protocol = std::str::from_utf8(header.value).ok().map(str::to_owned);
        }
    }
    if !accept_ok {
        return Err(RuntimeError::Backend(
            "Kubernetes attach failed Sec-WebSocket-Accept verification".into(),
        ));
    }
    let is_v5 = match protocol.as_deref() {
        Some("v5.channel.k8s.io") => true,
        Some("v4.channel.k8s.io") | None => false,
        Some(_) => {
            return Err(RuntimeError::Backend(
                "Kubernetes attach negotiated an unsupported subprotocol".into(),
            ));
        }
    };
    Ok(UpgradeResult::Upgraded { is_v5 })
}

async fn read_http_head<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<(Vec<u8>, Vec<u8>), RuntimeError> {
    let mut buffer = Vec::with_capacity(512);
    let mut chunk = [0u8; 512];
    loop {
        if let Some(pos) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            let split = pos + 4;
            let remainder = buffer.split_off(split);
            return Ok((buffer, remainder));
        }
        if buffer.len() >= MAX_HTTP_HEADER_BYTES {
            return Err(RuntimeError::OutputTooLarge);
        }
        let read = reader
            .read(&mut chunk)
            .await
            .map_err(|error| RuntimeError::io("read Kubernetes attach handshake", error))?;
        if read == 0 {
            return Err(RuntimeError::Backend(
                "Kubernetes attach closed during HTTP upgrade".into(),
            ));
        }
        buffer.extend_from_slice(&chunk[..read]);
    }
}

fn compute_accept(key: &str) -> String {
    let mut combined = Vec::with_capacity(key.len() + WS_GUID.len());
    combined.extend_from_slice(key.as_bytes());
    combined.extend_from_slice(WS_GUID.as_bytes());
    STANDARD.encode(digest(&SHA1_FOR_LEGACY_USE_ONLY, &combined).as_ref())
}
