use super::policy_server::PolicyProxyState;
use super::sni::{ensure_sni_matches, read_and_verify_client_hello};
use super::streaming::{ForwardTarget, ProxyBody, empty_body, forward_streaming, text_response};
use super::target::ensure_host_header_matches;
use crate::NetworkError;
use crate::prompt::PromptGrant;
use gatehouse_wire::TlsInspection;
use http::{Method, Request, Response, StatusCode};
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;
use tokio::sync::{OwnedSemaphorePermit, watch};
use tokio::time::Instant;
use tokio_rustls::TlsAcceptor;

const CONNECT_UPSTREAM_TIMEOUT: Duration = Duration::from_secs(10);
const INTERCEPT_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

pub(super) struct ConnectRequest {
    pub(super) host: String,
    pub(super) port: u16,
    pub(super) dial_port: u16,
    pub(super) addresses: Vec<IpAddr>,
    pub(super) grant: PromptGrant,
}

pub(super) fn handle_connect(
    req: Request<Incoming>,
    target: ConnectRequest,
    state: Arc<PolicyProxyState>,
    mut shutdown: watch::Receiver<bool>,
    permit: OwnedSemaphorePermit,
) -> Response<ProxyBody> {
    tokio::spawn(async move {
        // Keep the connection slot occupied for the entire lifetime of the CONNECT tunnel.
        let _permit = permit;
        let upgraded = tokio::select! {
            result = hyper::upgrade::on(req) => match result {
                Ok(upgraded) => upgraded,
                Err(_) => return,
            },
            _ = shutdown.changed() => return,
        };
        let client = TokioIo::new(upgraded);
        let result = match state.tls {
            TlsInspection::Passthrough => run_passthrough(client, target, shutdown).await,
            TlsInspection::Intercept => run_intercept(client, target, state, shutdown).await,
        };
        if let Err(error) = result {
            tracing::debug!(?error, "policy proxy CONNECT session closed");
        }
    });
    Response::builder()
        .status(StatusCode::OK)
        .body(empty_body())
        .expect("200 CONNECT response must be valid")
}

async fn run_passthrough(
    mut client: TokioIo<hyper::upgrade::Upgraded>,
    target: ConnectRequest,
    mut shutdown: watch::Receiver<bool>,
) -> Result<(), NetworkError> {
    if *shutdown.borrow() {
        return Ok(());
    }
    let client_hello = tokio::select! {
        result = read_and_verify_client_hello(&mut client, &target.host) => result?,
        _ = shutdown.changed() => return Ok(()),
    };
    let Some(mut upstream) =
        dial_checked(&target.addresses, target.dial_port, &mut shutdown).await?
    else {
        return Ok(());
    };
    tokio::select! {
        result = upstream.write_all(&client_hello) => result?,
        _ = shutdown.changed() => return Ok(()),
    }
    tokio::select! {
        result = tokio::io::copy_bidirectional(&mut client, &mut upstream) => {
            let _ = result?;
            Ok(())
        }
        _ = shutdown.changed() => Ok(()),
    }
}

async fn run_intercept(
    client: TokioIo<hyper::upgrade::Upgraded>,
    target: ConnectRequest,
    state: Arc<PolicyProxyState>,
    mut shutdown: watch::Receiver<bool>,
) -> Result<(), NetworkError> {
    if *shutdown.borrow() {
        return Ok(());
    }
    let cache = state
        .cert_cache
        .as_ref()
        .ok_or_else(|| NetworkError::Invalid("interception CA missing".into()))?;
    let server_config = cache.get_or_mint(&target.host)?;
    let tls_stream = tokio::select! {
        result = tokio::time::timeout(
            INTERCEPT_HANDSHAKE_TIMEOUT,
            TlsAcceptor::from(server_config).accept(client),
        ) => result.map_err(|_| NetworkError::Timeout)??,
        _ = shutdown.changed() => return Ok(()),
    };
    let sni = tls_stream.get_ref().1.server_name();
    ensure_sni_matches(&target.host, sni)?;

    let single_use = target.grant == PromptGrant::Once;
    let served_once = Arc::new(AtomicBool::new(false));
    let host = Arc::new(target.host);
    let addresses = Arc::new(target.addresses);
    let port = target.port;
    let dial_port = target.dial_port;

    let service = service_fn(move |req: Request<Incoming>| {
        let state = Arc::clone(&state);
        let host = Arc::clone(&host);
        let addresses = Arc::clone(&addresses);
        let served_once = Arc::clone(&served_once);
        async move {
            Ok::<_, Infallible>(
                handle_intercept_request(
                    req,
                    &state,
                    &host,
                    &addresses,
                    port,
                    dial_port,
                    single_use,
                    &served_once,
                )
                .await,
            )
        }
    });

    let mut conn = http1::Builder::new()
        .keep_alive(!single_use)
        .serve_connection(TokioIo::new(tls_stream), service);
    tokio::select! {
        result = &mut conn => {
            if let Err(error) = result {
                tracing::debug!(?error, "intercepted HTTP/1.1 connection ended");
            }
            Ok(())
        }
        _ = shutdown.changed() => {
            std::pin::Pin::new(&mut conn).graceful_shutdown();
            Ok(())
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_intercept_request(
    req: Request<Incoming>,
    state: &PolicyProxyState,
    host: &str,
    addresses: &[IpAddr],
    port: u16,
    dial_port: u16,
    single_use: bool,
    served_once: &AtomicBool,
) -> Response<ProxyBody> {
    if single_use && served_once.swap(true, Ordering::AcqRel) {
        return text_response(
            StatusCode::FORBIDDEN,
            "single-use network grant exhausted",
            true,
        );
    }
    if req.method() == Method::CONNECT {
        return text_response(
            StatusCode::METHOD_NOT_ALLOWED,
            "nested CONNECT is not allowed",
            true,
        );
    }
    if ensure_host_header_matches(req.headers(), host, port, 443).is_err() {
        return text_response(
            StatusCode::FORBIDDEN,
            "decrypted host header mismatch",
            true,
        );
    }
    let path_and_query = req
        .uri()
        .path_and_query()
        .map_or("/", http::uri::PathAndQuery::as_str)
        .to_owned();
    let forward_target = ForwardTarget {
        scheme: "https",
        host: host.to_owned(),
        port,
        dial_port,
        path_and_query,
        addresses: addresses.to_vec(),
    };
    match forward_streaming(req, forward_target, &state.upstream_roots, single_use).await {
        Ok(response) => response,
        Err(NetworkError::Denied) => {
            text_response(StatusCode::FORBIDDEN, "network access denied", single_use)
        }
        Err(NetworkError::Timeout) => {
            text_response(StatusCode::GATEWAY_TIMEOUT, "upstream timeout", single_use)
        }
        Err(_) => text_response(
            StatusCode::BAD_GATEWAY,
            "upstream request failed",
            single_use,
        ),
    }
}

async fn dial_checked(
    addresses: &[IpAddr],
    port: u16,
    shutdown: &mut watch::Receiver<bool>,
) -> Result<Option<TcpStream>, NetworkError> {
    // Enforce a total dial budget across all candidate IPs and cancel immediately on shutdown.
    let deadline = Instant::now() + CONNECT_UPSTREAM_TIMEOUT;
    let mut last_error = None;
    for ip in addresses {
        if Instant::now() >= deadline {
            return Err(NetworkError::Timeout);
        }
        let addr = SocketAddr::new(*ip, port);
        let attempt = tokio::select! {
            result = tokio::time::timeout_at(deadline, TcpStream::connect(addr)) => result,
            _ = shutdown.changed() => return Ok(None),
        };
        match attempt {
            Ok(Ok(stream)) => return Ok(Some(stream)),
            Ok(Err(error)) => last_error = Some(NetworkError::Io(error)),
            Err(_) => return Err(NetworkError::Timeout),
        }
    }
    Err(last_error.unwrap_or(NetworkError::Denied))
}
