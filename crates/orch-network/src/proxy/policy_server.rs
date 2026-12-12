use super::CertificateAuthority;
use super::cert_cache::LeafCertCache;
use super::dispatch::handle_request;
use crate::prompt::NetworkPromptBroker;
use crate::{NetworkError, PolicyEvaluator, Resolver};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use gatehouse_wire::TlsInspection;
use http::Request;
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};
use zeroize::Zeroizing;

pub(super) const MAX_PROXY_CONNECTIONS: usize = 64;
const ACCEPT_ERROR_BACKOFF: Duration = Duration::from_millis(50);

pub struct PolicyProxyConfig {
    pub bind_address: IpAddr,
    pub policy: PolicyEvaluator,
    pub resolver: Arc<dyn Resolver>,
    pub upstream_roots: Vec<reqwest::Certificate>,
    pub prompt_broker: Option<NetworkPromptBroker>,
    pub ca: Option<Arc<CertificateAuthority>>,
    #[cfg(test)]
    pub(crate) test_connect_override: Option<SocketAddr>,
}

/// Session-scoped authenticated HTTP/HTTPS proxy enforcing a three-mode `NetworkPolicy`.
pub struct PolicyProxyLease {
    address: SocketAddr,
    password: Zeroizing<String>,
    stopped: watch::Sender<bool>,
    tls: TlsInspection,
}

pub(super) struct PolicyProxyState {
    pub(super) policy: PolicyEvaluator,
    pub(super) tls: TlsInspection,
    pub(super) resolver: Arc<dyn Resolver>,
    pub(super) upstream_roots: Vec<reqwest::Certificate>,
    pub(super) prompt_broker: Option<NetworkPromptBroker>,
    pub(super) cert_cache: Option<LeafCertCache>,
    pub(super) authorization: Zeroizing<String>,
    #[cfg(test)]
    pub(super) test_connect_override: Option<SocketAddr>,
}

impl PolicyProxyLease {
    pub async fn bind(config: PolicyProxyConfig) -> Result<Self, NetworkError> {
        if config.bind_address.is_unspecified() || config.bind_address.is_multicast() {
            return Err(NetworkError::Invalid(
                "proxy bind_address must be a specific unicast address".into(),
            ));
        }
        let tls = config.policy.policy().tls;
        let cert_cache = match tls {
            TlsInspection::Passthrough => None,
            TlsInspection::Intercept => {
                let ca = config.ca.ok_or_else(|| {
                    NetworkError::Invalid("TLS interception requires a session CA".into())
                })?;
                Some(LeafCertCache::new(ca))
            }
        };
        let listener = TcpListener::bind(SocketAddr::new(config.bind_address, 0)).await?;
        let address = listener.local_addr()?;
        let mut entropy = [0_u8; 32];
        getrandom::fill(&mut entropy)
            .map_err(|_| NetworkError::Invalid("proxy entropy unavailable".into()))?;
        let password = Zeroizing::new(URL_SAFE_NO_PAD.encode(entropy));
        let credential = Zeroizing::new(format!("session:{}", *password));
        let authorization =
            Zeroizing::new(format!("Basic {}", STANDARD.encode(credential.as_bytes())));
        let (stopped, shutdown) = watch::channel(false);
        let state = Arc::new(PolicyProxyState {
            policy: config.policy,
            tls,
            resolver: config.resolver,
            upstream_roots: config.upstream_roots,
            prompt_broker: config.prompt_broker,
            cert_cache,
            authorization,
            #[cfg(test)]
            test_connect_override: config.test_connect_override,
        });
        tokio::spawn(serve_loop(listener, state, shutdown));
        Ok(Self {
            address,
            password,
            stopped,
            tls,
        })
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }
    pub fn password(&self) -> &str {
        &self.password
    }
    pub fn username(&self) -> &'static str {
        "session"
    }
    pub fn tls(&self) -> TlsInspection {
        self.tls
    }
}

impl Drop for PolicyProxyLease {
    fn drop(&mut self) {
        self.stopped.send_replace(true);
    }
}

async fn serve_loop(
    listener: TcpListener,
    state: Arc<PolicyProxyState>,
    mut shutdown: watch::Receiver<bool>,
) {
    let slots = Arc::new(Semaphore::new(MAX_PROXY_CONNECTIONS));
    loop {
        let accepted = tokio::select! {
            accepted = listener.accept() => accepted,
            _ = shutdown.changed() => return,
        };
        let (stream, _) = match accepted {
            Ok(pair) => pair,
            Err(error) => {
                // Keep listening across transient accept/FD errors until lease teardown.
                tracing::warn!(?error, "policy proxy accept failed");
                tokio::select! {
                    () = tokio::time::sleep(ACCEPT_ERROR_BACKOFF) => continue,
                    _ = shutdown.changed() => return,
                }
            }
        };
        let Ok(permit) = Arc::clone(&slots).try_acquire_owned() else {
            continue;
        };
        let state = Arc::clone(&state);
        let shutdown_rx = shutdown.clone();
        tokio::spawn(async move {
            serve_connection(stream, state, shutdown_rx, permit).await;
        });
    }
}

async fn serve_connection(
    stream: TcpStream,
    state: Arc<PolicyProxyState>,
    mut shutdown: watch::Receiver<bool>,
    permit: OwnedSemaphorePermit,
) {
    if *shutdown.borrow() {
        return;
    }
    // Hold the permit for plain HTTP connections or hand it off to upgraded CONNECT tunnels.
    let conn_permit = Arc::new(Mutex::new(Some(permit)));
    let single_use_exhausted = Arc::new(AtomicBool::new(false));
    let service_shutdown = shutdown.clone();
    let service_permit = Arc::clone(&conn_permit);
    let service = service_fn(move |req: Request<Incoming>| {
        let state = Arc::clone(&state);
        let shutdown = service_shutdown.clone();
        let single_use_exhausted = Arc::clone(&single_use_exhausted);
        let conn_permit = Arc::clone(&service_permit);
        async move {
            Ok::<_, Infallible>(
                handle_request(req, state, shutdown, single_use_exhausted, conn_permit).await,
            )
        }
    });
    let mut conn = http1::Builder::new()
        .serve_connection(TokioIo::new(stream), service)
        .with_upgrades();
    tokio::select! {
        result = &mut conn => {
            if let Err(error) = result {
                tracing::debug!(?error, "policy proxy connection closed");
            }
        }
        _ = shutdown.changed() => {
            std::pin::Pin::new(&mut conn).graceful_shutdown();
        }
    }
    drop(conn_permit);
}
