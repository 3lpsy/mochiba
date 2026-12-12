use gatehouse_wire::{DestinationPattern, NetworkRule, ServiceProtocol};
use std::net::IpAddr;

pub(crate) fn is_canonical_hostname(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 253
        && value.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        })
}

pub(crate) fn is_host_pattern_match(
    destination: &DestinationPattern,
    rule_protocol: ServiceProtocol,
    ports: &[u16],
    host: &str,
    port: u16,
    protocol: ServiceProtocol,
) -> bool {
    if rule_protocol != protocol || !ports.contains(&port) {
        return false;
    }
    match destination {
        DestinationPattern::Host { name } => host == name,
        DestinationPattern::Subdomains { suffix } => host
            .strip_suffix(suffix)
            .is_some_and(|prefix| prefix.len() > 1 && prefix.ends_with('.')),
        _ => false,
    }
}

pub(crate) fn is_host_match(
    rule: &NetworkRule,
    host: &str,
    port: u16,
    protocol: ServiceProtocol,
) -> bool {
    is_host_pattern_match(
        &rule.destination,
        rule.protocol,
        &rule.ports,
        host,
        port,
        protocol,
    )
}

pub(crate) fn is_ip_pattern_match(
    destination: &DestinationPattern,
    rule_protocol: ServiceProtocol,
    ports: &[u16],
    address: IpAddr,
    port: u16,
    protocol: ServiceProtocol,
) -> bool {
    if rule_protocol != protocol || !ports.contains(&port) {
        return false;
    }
    match *destination {
        DestinationPattern::Ip { address: allowed } => address == canonical(allowed),
        DestinationPattern::Cidr {
            address: network,
            prefix,
        } => match (address, network) {
            (IpAddr::V4(address), IpAddr::V4(network)) => is_in_network(
                u128::from(u32::from(address)),
                u128::from(u32::from(network)),
                prefix,
                32,
            ),
            (IpAddr::V6(address), IpAddr::V6(network)) => {
                is_in_network(u128::from(address), u128::from(network), prefix, 128)
            }
            _ => false,
        },
        _ => false,
    }
}

pub(crate) fn is_ip_match(
    rule: &NetworkRule,
    address: IpAddr,
    port: u16,
    protocol: ServiceProtocol,
) -> bool {
    is_ip_pattern_match(
        &rule.destination,
        rule.protocol,
        &rule.ports,
        address,
        port,
        protocol,
    )
}

fn is_in_network(address: u128, network: u128, prefix: u8, width: u8) -> bool {
    prefix == 0 || (prefix <= width && address >> (width - prefix) == network >> (width - prefix))
}

pub(crate) fn canonical(address: IpAddr) -> IpAddr {
    match address {
        IpAddr::V6(address) => address
            .to_ipv4_mapped()
            .map_or(IpAddr::V6(address), IpAddr::V4),
        other @ IpAddr::V4(_) => other,
    }
}

// Special-use ranges require an explicit IP allow, even when the hostname is allowed.
pub(crate) fn is_public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => {
            let [a, b, _, _] = address.octets();
            !address.is_private()
                && !address.is_loopback()
                && !address.is_link_local()
                && !address.is_multicast()
                && !address.is_unspecified()
                && !address.is_broadcast()
                && !address.is_documentation()
                && a != 0
                && a < 240
                && !(a == 100 && (64..=127).contains(&b))
                && !(a == 198 && (b == 18 || b == 19))
                && !(a == 192 && b == 0)
        }
        IpAddr::V6(address) => {
            // Only global-unicast 2000::/3; exclude documentation and transition mechanisms.
            let segments = address.segments();
            (segments[0] & 0xe000) == 0x2000
                && !(segments[0] == 0x2001 && (segments[1] < 0x200 || segments[1] == 0xdb8))
                && segments[0] != 0x2002
                && address.to_ipv4_mapped().is_none()
        }
    }
}
