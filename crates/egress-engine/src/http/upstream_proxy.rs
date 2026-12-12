use std::io::Cursor;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use gatehouse_wire::{DestinationPattern, SessionId, UpstreamProxyConfig, UpstreamProxyKind};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, RootCertStore};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use super::upstream_socks::{perform_http_connect, perform_socks5_connect};
use crate::{EgressError, SecretResolver};

const DIAL_CANDIDATE_TIMEOUT: Duration = Duration::from_secs(5);
const TLS_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);

/// Object-safe async byte stream returned by the unified native upstream dialer.
pub trait UpstreamIo: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> UpstreamIo for T {}

pub type BoxedUpstreamIo = Box<dyn UpstreamIo>;

/// Parameters for dialing an upstream TCP/TLS target directly or via an upstream proxy.
pub struct UpstreamDialSpec<'a> {
    pub session_id: SessionId,
    pub target_host: &'a str,
    pub target_port: u16,
    pub pinned_addrs: &'a [SocketAddr],
    pub use_tls: bool,
    pub alpn_protocols: Vec<Vec<u8>>,
    pub session_ca_pems: &'a [String],
    pub rule_ca_pem: Option<&'a str>,
    pub upstream_proxy: Option<&'a UpstreamProxyConfig>,
    pub secrets: &'a dyn SecretResolver,
}

/// Dials upstream natively over `TcpStream` + `tokio-rustls`; proxy failures NEVER fall back.
pub async fn dial_upstream(spec: &UpstreamDialSpec<'_>) -> Result<BoxedUpstreamIo, EgressError> {
    let raw_stream = match spec.upstream_proxy {
        Some(proxy) if !is_bypassed(proxy, spec.target_host, spec.pinned_addrs) => {
            dial_via_upstream_proxy(spec, proxy).await?
        }
        _ => dial_pinned_direct(spec.pinned_addrs).await?,
    };
    if !spec.use_tls {
        return Ok(raw_stream);
    }
    let tls_config = build_tls_client_config(
        spec.session_ca_pems,
        spec.rule_ca_pem,
        spec.alpn_protocols.clone(),
    )?;
    let server_name = parse_server_name(spec.target_host)?;
    let connector = TlsConnector::from(tls_config);
    let tls_stream = tokio::time::timeout(
        TLS_HANDSHAKE_TIMEOUT,
        connector.connect(server_name, raw_stream),
    )
    .await
    .map_err(|_| EgressError::Tls("upstream TLS handshake timed out".into()))?
    .map_err(|err| EgressError::Tls(format!("upstream TLS handshake failed: {err}")))?;
    Ok(Box::new(tls_stream))
}

async fn dial_pinned_direct(addrs: &[SocketAddr]) -> Result<BoxedUpstreamIo, EgressError> {
    if addrs.is_empty() {
        return Err(EgressError::Upstream(
            "no pinned destination addresses".into(),
        ));
    }
    let mut last_err = None;
    for &addr in addrs {
        match tokio::time::timeout(DIAL_CANDIDATE_TIMEOUT, TcpStream::connect(addr)).await {
            Ok(Ok(stream)) => {
                let _ = stream.set_nodelay(true);
                return Ok(Box::new(stream));
            }
            Ok(Err(err)) => last_err = Some(err.to_string()),
            Err(_) => last_err = Some("connect timed out".into()),
        }
    }
    Err(EgressError::Upstream(format!(
        "failed to dial pinned upstream: {}",
        last_err.unwrap_or_else(|| "unknown error".into())
    )))
}

async fn dial_via_upstream_proxy(
    spec: &UpstreamDialSpec<'_>,
    proxy: &UpstreamProxyConfig,
) -> Result<BoxedUpstreamIo, EgressError> {
    let tcp = tokio::time::timeout(
        DIAL_CANDIDATE_TIMEOUT,
        TcpStream::connect((proxy.host.as_str(), proxy.port)),
    )
    .await
    .map_err(|_| EgressError::Upstream("upstream proxy connect timed out".into()))?
    .map_err(|err| EgressError::Upstream(format!("upstream proxy connect failed: {err}")))?;
    let _ = tcp.set_nodelay(true);

    let proxy_auth = match &proxy.credential_slot {
        Some(slot) => Some(spec.secrets.resolve(spec.session_id, slot).await?),
        None => None,
    };

    match proxy.kind {
        UpstreamProxyKind::Http => {
            let mut stream: BoxedUpstreamIo = Box::new(tcp);
            perform_http_connect(
                &mut stream,
                spec.target_host,
                spec.target_port,
                proxy_auth.as_ref().and_then(|s| s.as_str().ok()),
            )
            .await?;
            Ok(stream)
        }
        UpstreamProxyKind::Https => {
            let tls_cfg = build_tls_client_config(
                spec.session_ca_pems,
                spec.rule_ca_pem,
                vec![b"http/1.1".to_vec()],
            )?;
            let server_name = parse_server_name(&proxy.host)?;
            let tls = tokio::time::timeout(
                TLS_HANDSHAKE_TIMEOUT,
                TlsConnector::from(tls_cfg).connect(server_name, tcp),
            )
            .await
            .map_err(|_| EgressError::Tls("upstream HTTPS proxy TLS timed out".into()))?
            .map_err(|err| EgressError::Tls(format!("upstream HTTPS proxy TLS failed: {err}")))?;
            let mut stream: BoxedUpstreamIo = Box::new(tls);
            perform_http_connect(
                &mut stream,
                spec.target_host,
                spec.target_port,
                proxy_auth.as_ref().and_then(|s| s.as_str().ok()),
            )
            .await?;
            Ok(stream)
        }
        UpstreamProxyKind::Socks5 => {
            let mut stream: BoxedUpstreamIo = Box::new(tcp);
            perform_socks5_connect(
                &mut stream,
                spec.target_host,
                spec.target_port,
                proxy_auth.as_ref().and_then(|s| s.as_str().ok()),
            )
            .await?;
            Ok(stream)
        }
    }
}

/// Builds a rustls `ClientConfig` with `webpki-roots` plus isolated session/rule CA PEMs.
pub fn build_tls_client_config(
    session_ca_pems: &[String],
    rule_ca_pem: Option<&str>,
    alpn_protocols: Vec<Vec<u8>>,
) -> Result<Arc<ClientConfig>, EgressError> {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    for pem in session_ca_pems {
        add_pem_certs(&mut roots, pem)?;
    }
    if let Some(pem) = rule_ca_pem {
        add_pem_certs(&mut roots, pem)?;
    }
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|err| EgressError::Tls(err.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = alpn_protocols;
    Ok(Arc::new(config))
}

fn add_pem_certs(roots: &mut RootCertStore, pem: &str) -> Result<(), EgressError> {
    let mut cursor = Cursor::new(pem.as_bytes());
    let certs: Vec<_> = rustls_pemfile::certs(&mut cursor)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|err| EgressError::Tls(format!("invalid upstream CA PEM: {err}")))?;
    for cert in certs {
        roots
            .add(cert)
            .map_err(|err| EgressError::Tls(format!("failed to trust upstream CA: {err}")))?;
    }
    Ok(())
}

fn parse_server_name(host: &str) -> Result<ServerName<'static>, EgressError> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        Ok(ServerName::IpAddress(ip.into()))
    } else {
        ServerName::try_from(host.to_owned())
            .map_err(|err| EgressError::Tls(format!("invalid TLS server name: {err}")))
    }
}

fn is_bypassed(proxy: &UpstreamProxyConfig, host: &str, addrs: &[SocketAddr]) -> bool {
    let host_lower = host.to_ascii_lowercase();
    proxy.bypass_hosts.iter().any(|pattern| match pattern {
        DestinationPattern::Host { name } => host_lower == name.to_ascii_lowercase(),
        DestinationPattern::Subdomains { suffix } => host_lower
            .strip_suffix(&suffix.to_ascii_lowercase())
            .is_some_and(|p| p.len() > 1 && p.ends_with('.')),
        DestinationPattern::Ip { address } => addrs.iter().any(|a| a.ip() == *address),
        DestinationPattern::Cidr { address, prefix } => {
            addrs.iter().any(|a| match (a.ip(), *address) {
                (IpAddr::V4(ip), IpAddr::V4(net)) => {
                    *prefix == 0
                        || (*prefix <= 32
                            && (u32::from(ip) >> (32 - *prefix))
                                == (u32::from(net) >> (32 - *prefix)))
                }
                (IpAddr::V6(ip), IpAddr::V6(net)) => {
                    *prefix == 0
                        || (*prefix <= 128
                            && (u128::from(ip) >> (128 - *prefix))
                                == (u128::from(net) >> (128 - *prefix)))
                }
                _ => false,
            })
        }
    })
}

pub(crate) fn format_authority(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}
