use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Returns whether an IP address is globally routable (blocking private, loopback, metadata, NAT64, and reserved ranges).
pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => is_public_v6(v6),
    }
}

/// Returns whether a domain name refers to localhost or a private/local suffix (stripping trailing dots).
pub fn is_private_domain(domain: &str) -> bool {
    let lower = domain.trim_end_matches('.').to_ascii_lowercase();
    lower.is_empty()
        || lower == "localhost"
        || lower.ends_with(".localhost")
        || lower.rsplit('.').next() == Some("local")
        || lower.ends_with(".internal")
}

fn is_public_v4(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    let is_this_network = o[0] == 0;
    let is_cgnat = o[0] == 100 && (o[1] & 0b1100_0000) == 64;
    let is_benchmark = o[0] == 198 && matches!(o[1], 18 | 19);
    let is_ietf = o[0] == 192 && o[1] == 0 && o[2] == 0;
    let is_reserved = o[0] >= 240;
    !(is_this_network
        || v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || v4.is_multicast()
        || v4.is_broadcast()
        || v4.is_documentation()
        || is_cgnat
        || is_benchmark
        || is_ietf
        || is_reserved)
}

fn is_public_v6(v6: Ipv6Addr) -> bool {
    if let Some(v4) = v6.to_ipv4_mapped() {
        return is_public_v4(v4);
    }
    let seg = v6.segments();
    let is_ula = (seg[0] & 0xfe00) == 0xfc00;
    let is_link_local = (seg[0] & 0xffc0) == 0xfe80;
    let is_doc = seg[0] == 0x2001 && seg[1] == 0x0db8;
    let is_discard = seg[0] == 0x0100 && seg[1] == 0 && seg[2] == 0 && seg[3] == 0;
    let is_nat64_well_known = seg[0] == 0x0064
        && seg[1] == 0xff9b
        && seg[2] == 0
        && seg[3] == 0
        && seg[4] == 0
        && seg[5] == 0;
    let is_nat64_local = seg[0] == 0x0064 && seg[1] == 0xff9b && seg[2] == 0x0001;
    !(v6.is_unspecified()
        || v6.is_loopback()
        || v6.is_multicast()
        || is_ula
        || is_link_local
        || is_doc
        || is_discard
        || is_nat64_well_known
        || is_nat64_local)
}
