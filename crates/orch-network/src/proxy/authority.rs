use crate::NetworkError;
use gatehouse_wire::ServiceGrant;

pub(super) fn ensure_authority(authority: &str, grant: &ServiceGrant) -> Result<(), NetworkError> {
    let scheme = if grant.protocol == gatehouse_wire::ServiceProtocol::Http {
        "http"
    } else {
        "https"
    };
    let url =
        url::Url::parse(&format!("{scheme}://{authority}")).map_err(|_| NetworkError::Denied)?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
        || url.port_or_known_default() != Some(grant.port)
        || authority.contains(['/', '\\', '@', '?', '#'])
    {
        return Err(NetworkError::Denied);
    }
    let is_same = match url.host() {
        Some(url::Host::Domain(host)) => host == grant.host,
        Some(url::Host::Ipv4(ip)) => grant.host.parse::<std::net::IpAddr>().ok() == Some(ip.into()),
        Some(url::Host::Ipv6(ip)) => grant.host.parse::<std::net::IpAddr>().ok() == Some(ip.into()),
        None => false,
    };
    if !is_same {
        return Err(NetworkError::Denied);
    }
    Ok(())
}
