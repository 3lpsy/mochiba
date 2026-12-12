use crate::NetworkError;
use gatehouse_wire::ServiceProtocol;
use http::header::HOST;
use http::{HeaderMap, Method, Request};
use http_body::Body as HttpBody;
use hyper::body::Incoming;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

pub(super) struct ParsedTarget {
    pub(super) is_connect: bool,
    pub(super) host: String,
    pub(super) port: u16,
    pub(super) protocol: ServiceProtocol,
    pub(super) path_and_query: Option<String>,
}

pub(super) fn parse_proxy_target(req: &Request<Incoming>) -> Result<ParsedTarget, NetworkError> {
    if req.method() == Method::CONNECT {
        if !req.body().is_end_stream() {
            return Err(NetworkError::Denied);
        }
        let authority = req.uri().to_string();
        let (host, port) = parse_authority_strict(&authority, None)?;
        if req.headers().contains_key(HOST) {
            ensure_host_header_matches(req.headers(), &host, port, 443)?;
        }
        return Ok(ParsedTarget {
            is_connect: true,
            host,
            port,
            protocol: ServiceProtocol::Https,
            path_and_query: None,
        });
    }
    let raw_uri = req.uri().to_string();
    let parsed = url::Url::parse(&raw_uri).map_err(|_| NetworkError::Denied)?;
    if parsed.scheme() != "http"
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.fragment().is_some()
    {
        return Err(NetworkError::Denied);
    }
    let port = parsed.port_or_known_default().ok_or(NetworkError::Denied)?;
    if port == 0 {
        return Err(NetworkError::Denied);
    }
    let host = canonical_url_host(&parsed)?;
    if req.headers().contains_key(HOST) {
        ensure_host_header_matches(req.headers(), &host, port, 80)?;
    }
    let path_and_query = parsed[url::Position::BeforePath..].to_owned();
    Ok(ParsedTarget {
        is_connect: false,
        host,
        port,
        protocol: ServiceProtocol::Http,
        path_and_query: Some(path_and_query),
    })
}

pub(super) fn ensure_host_header_matches(
    headers: &HeaderMap,
    expected_host: &str,
    expected_port: u16,
    default_port: u16,
) -> Result<(), NetworkError> {
    let mut values = headers.get_all(HOST).iter();
    let first = values.next().ok_or(NetworkError::Denied)?;
    if values.next().is_some() {
        return Err(NetworkError::Denied);
    }
    let raw = first.to_str().map_err(|_| NetworkError::Denied)?;
    let (host, port) = parse_authority_strict(raw, Some(default_port))?;
    if host != expected_host || port != expected_port {
        return Err(NetworkError::Denied);
    }
    Ok(())
}

pub(super) fn parse_authority_strict(
    authority: &str,
    default_port: Option<u16>,
) -> Result<(String, u16), NetworkError> {
    if authority.is_empty() || authority.contains(['/', '\\', '@', '?', '#', ' ', '\t', '\r', '\n'])
    {
        return Err(NetworkError::Denied);
    }
    if let Some(rest) = authority.strip_prefix('[') {
        let (raw_ip, tail) = rest.split_once(']').ok_or(NetworkError::Denied)?;
        let ip: Ipv6Addr = raw_ip.parse().map_err(|_| NetworkError::Denied)?;
        let port = parse_optional_port(tail, default_port)?;
        return Ok((ip.to_string(), port));
    }
    let (raw_host, port) = match authority.rsplit_once(':') {
        Some((host_part, port_part)) if !host_part.contains(':') => {
            let port = parse_nonzero_port(port_part)?;
            (host_part, port)
        }
        Some(_) => return Err(NetworkError::Denied),
        None => (authority, default_port.ok_or(NetworkError::Denied)?),
    };
    let host = canonical_non_bracket_host(raw_host)?;
    Ok((host, port))
}

fn parse_optional_port(tail: &str, default_port: Option<u16>) -> Result<u16, NetworkError> {
    if tail.is_empty() {
        default_port.ok_or(NetworkError::Denied)
    } else if let Some(port_part) = tail.strip_prefix(':') {
        parse_nonzero_port(port_part)
    } else {
        Err(NetworkError::Denied)
    }
}

fn parse_nonzero_port(raw: &str) -> Result<u16, NetworkError> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(NetworkError::Denied);
    }
    let port: u16 = raw.parse().map_err(|_| NetworkError::Denied)?;
    if port == 0 {
        return Err(NetworkError::Denied);
    }
    Ok(port)
}

fn canonical_non_bracket_host(raw: &str) -> Result<String, NetworkError> {
    if raw.is_empty() || raw.len() > 253 {
        return Err(NetworkError::Denied);
    }
    if let Ok(ip) = raw.parse::<Ipv4Addr>() {
        return Ok(ip.to_string());
    }
    let lower = raw.to_ascii_lowercase();
    if lower.parse::<IpAddr>().is_ok() {
        return Err(NetworkError::Denied);
    }
    let is_valid = lower.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    });
    if !is_valid {
        return Err(NetworkError::Denied);
    }
    Ok(lower)
}

fn canonical_url_host(url: &url::Url) -> Result<String, NetworkError> {
    match url.host() {
        Some(url::Host::Domain(domain)) => canonical_non_bracket_host(domain),
        Some(url::Host::Ipv4(ip)) => Ok(ip.to_string()),
        Some(url::Host::Ipv6(ip)) => Ok(ip.to_string()),
        None => Err(NetworkError::Denied),
    }
}
