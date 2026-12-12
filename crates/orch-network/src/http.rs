use crate::{NetworkError, ServiceGateway};
use gatehouse_wire::{ActorId, ServiceProtocol, SessionId};
use std::{net::SocketAddr, time::Duration};
use tokio::time::Instant;

/// Buffered application requests, limited to 1 MiB each way. Redirects are returned to callers.
pub struct HttpRequest {
    pub method: String,
    pub path: String,
    pub content_type: Option<String>,
    pub body: Vec<u8>,
}

pub struct HttpResponse {
    pub status: u16,
    pub content_type: Option<String>,
    pub body: Vec<u8>,
}

impl ServiceGateway {
    /// Terminates application HTTP at the gateway; HTTPS upstream certificates are always verified.
    pub async fn request(
        &self,
        actor: ActorId,
        session: SessionId,
        id: &str,
        request: HttpRequest,
    ) -> Result<HttpResponse, NetworkError> {
        self.request_with_headers(
            actor,
            session,
            id,
            request,
            std::collections::BTreeMap::new(),
        )
        .await
    }

    pub async fn request_with_headers(
        &self,
        actor: ActorId,
        session: SessionId,
        id: &str,
        request: HttpRequest,
        headers: std::collections::BTreeMap<String, String>,
    ) -> Result<HttpResponse, NetworkError> {
        ensure_headers(&headers)?;
        let _permit = self
            .connections
            .clone()
            .try_acquire_owned()
            .map_err(|_| NetworkError::Capacity)?;
        let installed = self
            .lock_grants()
            .get(id)
            .cloned()
            .ok_or(NetworkError::Denied)?;
        let grant = &installed.grant;
        if actor != grant.owner_id || session != grant.session_id {
            return Err(NetworkError::Denied);
        }
        let scheme = match grant.protocol {
            ServiceProtocol::Http => "http",
            ServiceProtocol::Https => "https",
            ServiceProtocol::Tcp
            | ServiceProtocol::Ws
            | ServiceProtocol::Wss
            | ServiceProtocol::Socks5
            | ServiceProtocol::GitSsh => return Err(NetworkError::Denied),
        };
        if !matches!(
            request.method.as_str(),
            "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE" | "OPTIONS"
        ) || !request.path.starts_with('/')
            || request.path.starts_with("//")
            || request.path.contains(['\\', '#'])
            || request.path.len() > 8192
            || request.body.len() > 1024 * 1024
        {
            return Err(NetworkError::Invalid(
                "invalid or oversized HTTP request".into(),
            ));
        }
        let mut revoked = installed.revoked.subscribe();
        if *revoked.borrow() || Instant::now() >= installed.deadline {
            return Err(NetworkError::Expired);
        }
        let operation = async {
            let addresses = match grant.host.parse() {
                Ok(address) => vec![address],
                Err(_) => self.resolver.resolve(&grant.host).await?,
            };
            self.policy
                .ensure_allowed(&grant.host, &addresses, grant.port, grant.protocol)?;
            let url = destination_url(grant, scheme, &request.path)?;
            let sockets: Vec<_> = addresses
                .into_iter()
                .map(|ip| SocketAddr::new(ip, grant.port))
                .collect();
            let mut client = reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(30))
                .resolve_to_addrs(&grant.host, &sockets);
            for certificate in &self.upstream_roots {
                client = client.add_root_certificate(certificate.clone());
            }
            let client = client.build().map_err(NetworkError::Http)?;
            let method = reqwest::Method::from_bytes(request.method.as_bytes())
                .map_err(|_| NetworkError::Invalid("invalid HTTP method".into()))?;
            let mut outgoing = client.request(method, url).body(request.body);
            for (name, value) in headers {
                outgoing = outgoing.header(name, value);
            }
            if let Some(content_type) = request.content_type {
                if content_type.len() > 256 {
                    return Err(NetworkError::Invalid("content type too long".into()));
                }
                outgoing = outgoing.header(reqwest::header::CONTENT_TYPE, content_type);
            }
            collect_response(outgoing.send().await.map_err(NetworkError::Http)?).await
        };
        tokio::select! {
            result = tokio::time::timeout(Duration::from_secs(30), operation) => result.map_err(|_| NetworkError::Timeout)?,
            _ = revoked.changed() => Err(NetworkError::Expired),
            () = tokio::time::sleep_until(installed.deadline) => Err(NetworkError::Expired),
        }
    }
}

fn destination_url(
    grant: &gatehouse_wire::ServiceGrant,
    scheme: &str,
    path: &str,
) -> Result<url::Url, NetworkError> {
    let host = if grant.host.contains(':') {
        format!("[{}]", grant.host)
    } else {
        grant.host.clone()
    };
    let url = url::Url::parse(&format!("{scheme}://{host}:{}{path}", grant.port))
        .map_err(|_| NetworkError::Invalid("invalid HTTP path".into()))?;
    let is_same_host = match url.host() {
        Some(url::Host::Domain(host)) => host == grant.host,
        Some(url::Host::Ipv4(ip)) => grant.host.parse::<std::net::IpAddr>().ok() == Some(ip.into()),
        Some(url::Host::Ipv6(ip)) => grant.host.parse::<std::net::IpAddr>().ok() == Some(ip.into()),
        None => false,
    };
    if !is_same_host {
        return Err(NetworkError::Denied);
    }
    Ok(url)
}

fn ensure_headers(
    headers: &std::collections::BTreeMap<String, String>,
) -> Result<(), NetworkError> {
    if headers.len() > 48
        || headers
            .iter()
            .map(|(name, value)| name.len() + value.len())
            .sum::<usize>()
            > 16_384
    {
        return Err(NetworkError::Capacity);
    }
    for (name, value) in headers {
        if matches!(
            name.to_ascii_lowercase().as_str(),
            "host"
                | "content-length"
                | "transfer-encoding"
                | "connection"
                | "proxy-authorization"
                | "proxy-authenticate"
                | "upgrade"
                | "te"
                | "trailer"
                | "keep-alive"
                | "expect"
        ) || reqwest::header::HeaderName::from_bytes(name.as_bytes()).is_err()
            || reqwest::header::HeaderValue::from_str(value).is_err()
        {
            return Err(NetworkError::Denied);
        }
    }
    Ok(())
}

async fn collect_response(mut response: reqwest::Response) -> Result<HttpResponse, NetworkError> {
    let status = response.status().as_u16();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .filter(|value| value.len() <= 256)
        .map(str::to_owned);
    if content_type.as_deref().is_some_and(|value| {
        value
            .split(';')
            .next()
            .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("text/event-stream"))
    }) {
        return Err(NetworkError::StreamingUnsupported);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(NetworkError::Http)? {
        if body.len() + chunk.len() > 1024 * 1024 {
            return Err(NetworkError::Capacity);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(HttpResponse {
        status,
        content_type,
        body,
    })
}
