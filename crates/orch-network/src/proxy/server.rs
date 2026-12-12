use super::{
    CertificateAuthority, authority::ensure_authority, forwarding::forward, framing::read_request,
};
use crate::gateway::InstalledGrant;
use crate::{NetworkError, ServiceGateway};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use gatehouse_wire::{ActorId, ServiceProtocol};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    io::AsyncWriteExt,
    net::{TcpListener, TcpStream},
    sync::{Semaphore, watch},
};
use tokio_rustls::TlsAcceptor;
use zeroize::Zeroizing;

/// Dropping a lease shuts down its listener and every connection. Credentials are never Debug.
pub struct ProxyLease {
    address: SocketAddr,
    password: Zeroizing<String>,
    stopped: watch::Sender<bool>,
}

impl ProxyLease {
    pub async fn bind(
        gateway: Arc<ServiceGateway>,
        controller: ActorId,
        id: &str,
        ca: &CertificateAuthority,
    ) -> Result<Self, NetworkError> {
        if controller != gateway.controller {
            return Err(NetworkError::Denied);
        }
        let grant = gateway
            .lock_grants()
            .get(id)
            .cloned()
            .ok_or(NetworkError::Denied)?;
        if grant.grant.protocol == ServiceProtocol::Tcp {
            return Err(NetworkError::Denied);
        }
        if *grant.revoked.borrow() || tokio::time::Instant::now() >= grant.deadline {
            return Err(NetworkError::Expired);
        }
        let tls = TlsAcceptor::from(ca.server_config(&grant.grant.host)?);
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let mut entropy = [0_u8; 32];
        getrandom::fill(&mut entropy)
            .map_err(|_| NetworkError::Invalid("proxy entropy unavailable".into()))?;
        let password = Zeroizing::new(URL_SAFE_NO_PAD.encode(entropy));
        let credential = Zeroizing::new(format!("session:{}", *password));
        let authorization = Arc::new(Zeroizing::new(format!(
            "Basic {}",
            STANDARD.encode(credential.as_bytes())
        )));
        let (stopped, shutdown) = watch::channel(false);
        tokio::spawn(serve(
            listener,
            gateway,
            grant,
            tls,
            authorization,
            shutdown,
        ));
        Ok(Self {
            address,
            password,
            stopped,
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
}

impl Drop for ProxyLease {
    fn drop(&mut self) {
        self.stopped.send_replace(true);
    }
}

async fn serve(
    listener: TcpListener,
    gateway: Arc<ServiceGateway>,
    grant: Arc<InstalledGrant>,
    tls: TlsAcceptor,
    authorization: Arc<Zeroizing<String>>,
    mut shutdown: watch::Receiver<bool>,
) {
    let slots = Arc::new(Semaphore::new(32));
    let mut revoked = grant.revoked.subscribe();
    loop {
        let accepted = tokio::select! {
            accepted = listener.accept() => accepted,
            _ = shutdown.changed() => return,
            _ = revoked.changed() => return,
            () = tokio::time::sleep_until(grant.deadline) => return,
        };
        let Ok((stream, _)) = accepted else {
            return;
        };
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            continue;
        };
        let (gateway, grant, tls, authorization) = (
            gateway.clone(),
            grant.clone(),
            tls.clone(),
            authorization.clone(),
        );
        let mut stopped = shutdown.clone();
        let mut revoked = grant.revoked.subscribe();
        tokio::spawn(async move {
            let _permit = permit;
            if *stopped.borrow() || *revoked.borrow() {
                return;
            }
            tokio::select! {
                _ = tokio::time::timeout(Duration::from_secs(30), connection(stream, &gateway, &grant, tls, &authorization)) => {},
                _ = stopped.changed() => {},
                _ = revoked.changed() => {},
                () = tokio::time::sleep_until(grant.deadline) => {},
            }
        });
    }
}

async fn connection(
    mut stream: TcpStream,
    gateway: &ServiceGateway,
    grant: &InstalledGrant,
    tls: TlsAcceptor,
    authorization: &str,
) -> Result<(), NetworkError> {
    let mut request = read_request(&mut stream).await?;
    let supplied = request
        .headers
        .remove("proxy-authorization")
        .unwrap_or_default();
    if !is_ct_equal(supplied.as_bytes(), authorization.as_bytes()) {
        stream.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"session\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await?;
        return Err(NetworkError::Denied);
    }
    if grant.grant.protocol == ServiceProtocol::Https {
        if request.method != "CONNECT" {
            return Err(NetworkError::Denied);
        }
        ensure_authority(&request.target, &grant.grant)?;
        ensure_authority(
            request.headers.get("host").ok_or(NetworkError::Denied)?,
            &grant.grant,
        )?;
        stream
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await?;
        let mut stream = tls.accept(stream).await?;
        let sni = stream.get_ref().1.server_name();
        let is_ip = grant.grant.host.parse::<std::net::IpAddr>().is_ok();
        if (is_ip && sni.is_some()) || (!is_ip && sni != Some(grant.grant.host.as_str())) {
            return Err(NetworkError::Denied);
        }
        let request = read_request(&mut stream).await?;
        forward(&mut stream, request, gateway, grant, false).await
    } else {
        forward(&mut stream, request, gateway, grant, true).await
    }
}

fn is_ct_equal(left: &[u8], right: &[u8]) -> bool {
    use subtle::ConstantTimeEq;
    bool::from(left.ct_eq(right))
}
