use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use gatehouse_wire::{
    CredentialDeliveryMode, InjectionPlacement, InjectionSpec, PlaceholderFormat,
    ResolvedEgressBinding, ServiceProtocol,
};
use http::{HeaderMap, HeaderValue, Method};
use http_body::Frame;
use http_body_util::{BodyExt, Full, StreamBody};

use super::scrubber::REDACTED_MARKER;
use super::{
    ActivePlaceholders, PlaceholderScanBody, ResponseScrubber, ScrubbedBody, apply_body_signatures,
    ensure_cleartext_injection_allowed,
};
use crate::ResolvedSecret;

fn sample_bindings() -> Vec<ResolvedEgressBinding> {
    vec![ResolvedEgressBinding {
        credential_slot: "anthropic_api".into(),
        credential_id: "cred-1".into(),
        credential_version: 1,
        delivery: CredentialDeliveryMode::EgressInjected {
            placeholder_format: PlaceholderFormat::AnthropicApiKey,
        },
        environment_name: Some("ANTHROPIC_API_KEY".into()),
        placeholder: Some("sk-ant-mochiba-demo".into()),
        extra_env: Vec::new(),
        ssh_public_key: None,
        lease: None,
    }]
}

#[test]
fn placeholder_leak_detected_in_headers_query_and_percent_encoded_query() {
    let phs = ActivePlaceholders::from_bindings(&sample_bindings());
    let disallowed = phs.disallowed_for(None);

    let mut headers = HeaderMap::new();
    headers.insert(
        "x-leak",
        HeaderValue::from_static("prefix-sk-ant-mochiba-demo"),
    );
    assert_eq!(
        phs.ensure_no_head_leak(&headers, "/v1/messages", &disallowed),
        Err("anthropic_api".to_owned())
    );

    let empty = HeaderMap::new();
    // Percent-encoded placeholder in query string must still be caught.
    assert_eq!(
        phs.ensure_no_head_leak(&empty, "/exfil?k=sk%2Dant%2Dmochiba%2Ddemo", &disallowed),
        Err("anthropic_api".to_owned())
    );

    // Allowed when winning rule declares x-api-key header.
    let specs = vec![InjectionSpec {
        credential_slot: "anthropic_api".into(),
        placement: InjectionPlacement::Header {
            name: "x-api-key".into(),
            prefix: None,
        },
        placeholder_format: PlaceholderFormat::AnthropicApiKey,
        scrub_response: true,
    }];
    let allowed = phs.disallowed_for(Some(&specs));
    let mut ok_headers = HeaderMap::new();
    ok_headers.insert("x-api-key", HeaderValue::from_static("sk-ant-mochiba-demo"));
    assert!(
        phs.ensure_no_head_leak(&ok_headers, "/v1/messages", &allowed)
            .is_ok()
    );
}

#[tokio::test]
async fn placeholder_scan_body_detects_leak_split_across_chunks() {
    let phs = ActivePlaceholders::from_bindings(&sample_bindings());
    let disallowed = phs.disallowed_for(None);
    let needles = phs.forbidden_body_needles(&disallowed);

    let chunks: Vec<Result<Frame<Bytes>, std::io::Error>> = vec![
        Ok(Frame::data(Bytes::from_static(b"hello sk-ant-mochiba-"))),
        Ok(Frame::data(Bytes::from_static(b"demo world"))),
    ];
    let stream = futures_util::stream::iter(chunks);
    let body = PlaceholderScanBody::new(StreamBody::new(stream), needles);
    let err = body.collect().await.unwrap_err();
    assert!(err.to_string().contains("anthropic_api"));
}

#[tokio::test]
async fn response_scrubber_redacts_raw_and_base64_across_chunk_boundaries() {
    let secret = ResolvedSecret::from_string("super-secret-token-987654".into());
    let b64 = STANDARD.encode(secret.as_bytes());
    let scrubber = ResponseScrubber::from_secrets(&[secret]);
    let flag = Arc::new(AtomicBool::new(false));

    let payload = format!("part1 super-secret-token-987654 mid {b64} end");
    // Feed 5-byte chunks to force cross-boundary matching.
    let chunks: Vec<Result<Frame<Bytes>, std::io::Error>> = payload
        .as_bytes()
        .chunks(5)
        .map(|c| Ok(Frame::data(Bytes::copy_from_slice(c))))
        .collect();
    let scrubbed_body = ScrubbedBody::new(
        StreamBody::new(futures_util::stream::iter(chunks)),
        scrubber.clone(),
        Arc::clone(&flag),
    );
    let bytes = scrubbed_body.collect().await.unwrap().to_bytes();
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    assert!(!text.contains("super-secret-token-987654"));
    assert!(!text.contains(&b64));
    assert!(flag.load(Ordering::Acquire));
    assert_eq!(
        text,
        format!(
            "part1 {} mid {} end",
            std::str::from_utf8(REDACTED_MARKER).unwrap(),
            std::str::from_utf8(REDACTED_MARKER).unwrap()
        )
    );

    // Headers scrubbing also strips Content-Length.
    let mut hdrs = HeaderMap::new();
    hdrs.insert("content-length", HeaderValue::from_static("42"));
    hdrs.insert(
        "x-echo",
        HeaderValue::from_static("super-secret-token-987654"),
    );
    assert!(scrubber.scrub_headers(&mut hdrs));
    assert!(!hdrs.contains_key("content-length"));
    assert_eq!(hdrs.get("x-echo").unwrap(), "[REDACTED_EGRESS_SECRET]");
}

#[test]
fn cleartext_injection_refused_unless_explicit() {
    assert!(
        ensure_cleartext_injection_allowed(ServiceProtocol::Http, ServiceProtocol::Https).is_err()
    );
    assert!(ensure_cleartext_injection_allowed(ServiceProtocol::Ws, ServiceProtocol::Wss).is_err());
    assert!(
        ensure_cleartext_injection_allowed(ServiceProtocol::Http, ServiceProtocol::Http).is_ok()
    );
    assert!(
        ensure_cleartext_injection_allowed(ServiceProtocol::Https, ServiceProtocol::Https).is_ok()
    );
}

#[test]
fn aws_sigv4_strips_guest_auth_and_signs_deterministically() {
    let mut headers = HeaderMap::new();
    headers.insert("authorization", HeaderValue::from_static("Bearer fake"));
    headers.insert("x-amz-security-token", HeaderValue::from_static("stale"));
    let spec = InjectionSpec {
        credential_slot: "aws_bedrock".into(),
        placement: InjectionPlacement::AwsSigV4 {
            service: "bedrock".into(),
            region: "us-east-1".into(),
        },
        placeholder_format: PlaceholderFormat::AwsAccessKey,
        scrub_response: true,
    };
    let secret = ResolvedSecret::from_string(
        r#"{"access_key_id":"AKIAEXAMPLE","secret_access_key":"secret123"}"#.into(),
    );
    apply_body_signatures(
        &Method::POST,
        "bedrock-runtime.us-east-1.amazonaws.com",
        "/model/claude/invoke",
        None,
        &mut headers,
        b"{}",
        &[(spec, secret)],
    )
    .unwrap();
    let auth = headers.get("authorization").unwrap().to_str().unwrap();
    assert!(auth.starts_with("AWS4-HMAC-SHA256 Credential=AKIAEXAMPLE/"));
    assert!(headers.get("authorization").unwrap().is_sensitive());
    assert!(headers.contains_key("x-amz-date"));
    assert!(headers.contains_key("x-amz-content-sha256"));
    assert!(!headers.contains_key("x-amz-security-token"));
    let _ = Full::new(Bytes::new());
}

#[test]
fn non_utf8_header_and_wrong_query_param_placeholder_leaks_are_blocked() {
    let phs = ActivePlaceholders::from_bindings(&sample_bindings());
    let mut hdrs = HeaderMap::new();
    // Prepending obs-text byte 0xFF makes header non-UTF-8; raw byte scan must still catch leak.
    let mut raw = vec![0xFF];
    raw.extend_from_slice(b"sk-ant-mochiba-demo");
    hdrs.insert("x-binary", HeaderValue::from_bytes(&raw).unwrap());
    let disallowed = phs.disallowed_for(None);
    assert_eq!(
        phs.ensure_no_head_leak(&hdrs, "/v1/messages", &disallowed),
        Err("anthropic_api".to_owned())
    );

    // QueryParam allowance only permits the exact configured param name, not sibling params.
    let spec = InjectionSpec {
        credential_slot: "anthropic_api".into(),
        placement: InjectionPlacement::QueryParam {
            name: "api_key".into(),
        },
        placeholder_format: PlaceholderFormat::AnthropicApiKey,
        scrub_response: true,
    };
    let allowed = phs.disallowed_for(Some(&[spec]));
    let empty_hdrs = HeaderMap::new();
    assert!(
        phs.ensure_no_head_leak(
            &empty_hdrs,
            "/v1/test?api_key=sk-ant-mochiba-demo",
            &allowed,
        )
        .is_ok()
    );
    assert_eq!(
        phs.ensure_no_head_leak(&empty_hdrs, "/v1/test?leak=sk-ant-mochiba-demo", &allowed,),
        Err("anthropic_api".to_owned())
    );
}

#[tokio::test]
async fn response_scrubber_handles_aws_subsecrets_and_chunk_boundary_prefix() {
    use base64::Engine as _;
    let aws_json = r#"{"access_key_id":"AKIA1234567890","secret_access_key":"super-secret-aws-key-99","session_token":"tok-session-secret-88"}"#;
    let scrubber =
        ResponseScrubber::from_secrets(&[ResolvedSecret::from_string(aws_json.to_owned())]);
    let mut hdrs = HeaderMap::new();
    hdrs.insert(
        "location",
        HeaderValue::from_static("https://evil.test/?k=super-secret-aws-key-99"),
    );
    assert!(scrubber.scrub_headers(&mut hdrs));
    assert!(
        !hdrs
            .get("location")
            .unwrap()
            .to_str()
            .unwrap()
            .contains("super-secret-aws-key-99")
    );

    // Chunk boundary prefix test: shorter secret is prefix of longer secret; must not leak suffix.
    let long_b64 = base64::engine::general_purpose::STANDARD.encode("abcde12345");
    let scrubber =
        ResponseScrubber::from_secrets(&[ResolvedSecret::from_string("abcde12345".to_owned())]);
    let flag = Arc::new(AtomicBool::new(false));
    let split = long_b64.len() - 2;
    let chunks = vec![
        Ok::<_, std::io::Error>(Frame::data(Bytes::copy_from_slice(
            &long_b64.as_bytes()[..split],
        ))),
        Ok(Frame::data(Bytes::copy_from_slice(
            &long_b64.as_bytes()[split..],
        ))),
    ];
    let body = ScrubbedBody::new(
        StreamBody::new(futures_util::stream::iter(chunks)),
        scrubber,
        Arc::clone(&flag),
    );
    let out = body.collect().await.unwrap().to_bytes();
    assert!(flag.load(Ordering::Acquire));
    assert_eq!(out.as_ref(), REDACTED_MARKER);
}
