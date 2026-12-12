use super::*;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use url::Url;

#[test]
fn rejects_non_public_ips_and_accepts_public_ips() {
    let denied = [
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V4(Ipv4Addr::new(0, 0, 0, 1)),
        IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)),
        IpAddr::V4(Ipv4Addr::new(172, 16, 0, 1)),
        IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1)),
        IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)),
        IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1)),
        IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        IpAddr::V4(Ipv4Addr::new(224, 0, 0, 1)),
        IpAddr::V6(Ipv6Addr::LOCALHOST),
        IpAddr::V6("fc00::1".parse().unwrap()),
        IpAddr::V6("fe80::1".parse().unwrap()),
        IpAddr::V6("::ffff:127.0.0.1".parse().unwrap()),
        IpAddr::V6("::ffff:169.254.169.254".parse().unwrap()),
        IpAddr::V6("64:ff9b::127.0.0.1".parse().unwrap()),
        IpAddr::V6("64:ff9b:1::1".parse().unwrap()),
    ];
    for ip in denied {
        assert!(!is_public_ip(ip), "expected {ip} to be rejected");
    }
    assert!(is_public_ip(IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))));
    assert!(is_public_ip(IpAddr::V6(
        "2606:2800:220:1:248:1893:25c8:1946".parse().unwrap()
    )));
}

#[test]
fn validates_https_urls_and_respects_allowlist() {
    let strict = OutboundHttpPolicy::default();
    for bad in [
        "http://git.example.org/org/repo.git",
        "https://user:pass@git.example.org/org/repo.git",
        "https://127.0.0.1/org/repo.git",
        "https://0.0.0.1/org/repo.git",
        "https://169.254.169.254/latest/meta-data",
        "https://localhost/org/repo.git",
        "https://localhost./org/repo.git",
        "https://git.internal/org/repo.git",
        "https://git.internal./org/repo.git",
        "https://printer.local./org/repo.git",
        "https://git.example.org:8443/org/repo.git",
    ] {
        let url = Url::parse(bad).unwrap();
        assert!(
            validate_https_url(&url, &strict).is_err(),
            "expected {bad} rejected"
        );
    }
    let good = Url::parse("https://git.example.org/org/repo.git").unwrap();
    assert!(validate_https_url(&good, &strict).is_ok());

    let mut allow = OutboundHttpPolicy::default();
    allow
        .allowed_private_hosts
        .insert("git.internal:8443".into());
    let private_ok = Url::parse("https://git.internal:8443/org/repo.git").unwrap();
    assert!(validate_https_url(&private_ok, &allow).is_ok());
}
