use http::{HeaderMap, HeaderValue, Method, Request, StatusCode, Version};

use super::websocket::{is_websocket_upgrade_request, validate_websocket_handshake};
use super::{
    ForwardTarget, compute_websocket_accept, ensure_authority_consistent, ensure_sni_matches,
    is_sensitive_header, sanitize_path_for_telemetry,
};

#[test]
fn authority_consistency_enforces_http1_host_and_http2_authority() {
    let target = ForwardTarget {
        host: "api.example.com".into(),
        port: 443,
        is_tls: true,
        resolved_ips: Vec::new(),
        pinned_addrs: Vec::new(),
    };
    let ok_h1 = Request::builder()
        .uri("/v1/items")
        .header("host", "api.example.com")
        .body(())
        .unwrap();
    assert!(ensure_authority_consistent(&ok_h1, &target).is_ok());

    let bad_h1 = Request::builder()
        .uri("/v1/items")
        .header("host", "evil.example.com")
        .body(())
        .unwrap();
    assert_eq!(
        ensure_authority_consistent(&bad_h1, &target),
        Err(StatusCode::MISDIRECTED_REQUEST)
    );

    let ok_h2 = Request::builder()
        .version(Version::HTTP_2)
        .uri("https://api.example.com:443/v1/items")
        .header("host", "api.example.com")
        .body(())
        .unwrap();
    assert!(ensure_authority_consistent(&ok_h2, &target).is_ok());

    // HTTP/2 mismatched :authority and Host must be rejected.
    let bad_h2 = Request::builder()
        .version(Version::HTTP_2)
        .uri("https://api.example.com/v1/items")
        .header("host", "other.example.com")
        .body(())
        .unwrap();
    assert_eq!(
        ensure_authority_consistent(&bad_h2, &target),
        Err(StatusCode::MISDIRECTED_REQUEST)
    );
}

#[test]
fn telemetry_redaction_strips_query_values_and_identifies_sensitive_headers() {
    assert_eq!(
        sanitize_path_for_telemetry("/v1/search", Some("q=secret&token=xyz&valueless_secret")),
        "/v1/search?q&token"
    );
    assert!(is_sensitive_header("Authorization"));
    assert!(is_sensitive_header("X-Api-Key"));
    assert!(is_sensitive_header("sec-websocket-key"));
    assert!(!is_sensitive_header("content-type"));
}

#[test]
fn websocket_handshake_computes_rfc6455_accept() {
    // Official RFC 6455 test vector.
    assert_eq!(
        compute_websocket_accept("dGhlIHNhbXBsZSBub25jZQ=="),
        "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
    );
    let mut headers = HeaderMap::new();
    headers.insert("upgrade", HeaderValue::from_static("websocket"));
    headers.insert("connection", HeaderValue::from_static("Upgrade"));
    headers.insert("sec-websocket-version", HeaderValue::from_static("13"));
    headers.insert(
        "sec-websocket-key",
        HeaderValue::from_static("dGhlIHNhbXBsZSBub25jZQ=="),
    );
    assert!(is_websocket_upgrade_request(&Method::GET, &headers));
    let (_, accept) = validate_websocket_handshake(&headers).unwrap();
    assert_eq!(accept, "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
}

#[test]
fn sni_validation_matches_hostname_and_rejects_sni_for_ip_literals() {
    assert!(ensure_sni_matches("api.example.com", Some("API.EXAMPLE.COM")).is_ok());
    assert!(ensure_sni_matches("api.example.com", Some("other.example.com")).is_err());
    assert!(ensure_sni_matches("api.example.com", None).is_err());
    assert!(ensure_sni_matches("93.184.216.34", None).is_ok());
    assert!(ensure_sni_matches("93.184.216.34", Some("93.184.216.34")).is_err());
}
