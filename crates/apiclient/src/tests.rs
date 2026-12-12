use std::collections::VecDeque;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::{
    ApiBytesResponse, ApiClient, ApiClientError, ApiFailure, ApiRequest, ApiResponse, BoundedBody,
    HttpTransport, Method, RESPONSE_LIMIT, Transport,
};

#[derive(Debug, Clone, Eq, PartialEq)]
struct RecordedFailure {
    method: Method,
    url: String,
    kind: &'static str,
    status: Option<u16>,
    body: Option<String>,
    is_reported: bool,
}

#[derive(Default)]
struct MockTransport {
    requests: Mutex<Vec<ApiRequest>>,
    responses: Mutex<VecDeque<Result<ApiResponse, ApiClientError>>>,
    bytes_responses: Mutex<VecDeque<Result<ApiBytesResponse, ApiClientError>>>,
    failures: Mutex<Vec<RecordedFailure>>,
}

impl MockTransport {
    fn push_response(&self, response: Result<ApiResponse, ApiClientError>) {
        self.responses.lock().unwrap().push_back(response);
    }

    fn push_bytes_response(&self, response: Result<ApiBytesResponse, ApiClientError>) {
        self.bytes_responses.lock().unwrap().push_back(response);
    }

    fn take_requests(&self) -> Vec<ApiRequest> {
        std::mem::take(&mut *self.requests.lock().unwrap())
    }

    fn take_failures(&self) -> Vec<RecordedFailure> {
        std::mem::take(&mut *self.failures.lock().unwrap())
    }
}

impl Transport for MockTransport {
    fn send(
        &self,
        request: ApiRequest,
    ) -> impl Future<Output = Result<ApiResponse, ApiClientError>> {
        self.requests.lock().unwrap().push(request);
        let next = self
            .responses
            .lock()
            .unwrap()
            .pop_front()
            .expect("mock transport response queue was empty");
        std::future::ready(next)
    }

    fn send_bytes(
        &self,
        request: ApiRequest,
    ) -> impl Future<Output = Result<ApiBytesResponse, ApiClientError>> {
        self.requests.lock().unwrap().push(request);
        let next = self
            .bytes_responses
            .lock()
            .unwrap()
            .pop_front()
            .expect("mock transport bytes response queue was empty");
        std::future::ready(next)
    }

    fn report(&self, failure: &ApiFailure<'_>) {
        self.failures.lock().unwrap().push(RecordedFailure {
            method: failure.method,
            url: failure.url(),
            kind: failure.kind(),
            status: failure.error.status(),
            body: failure.body.map(str::to_owned),
            is_reported: failure.error.is_reported(),
        });
    }
}

#[derive(Debug, Deserialize, Serialize, Eq, PartialEq)]
struct Payload {
    ok: bool,
    label: String,
}

#[tokio::test]
async fn get_and_mutate_encode_requests_and_decode_responses() {
    let transport = MockTransport::default();
    transport.push_response(Ok(ApiResponse {
        status: 200,
        body: r#"{"ok":true,"label":"catalog"}"#.to_owned(),
    }));
    transport.push_response(Ok(ApiResponse {
        status: 200,
        body: r#"{"ok":true,"label":"updated"}"#.to_owned(),
    }));
    transport.push_response(Ok(ApiResponse {
        status: 204,
        body: String::new(),
    }));

    let client = ApiClient::new(transport);
    let read: Payload = client
        .get_json("/api/v1/catalog/sessions?after=cursor-1")
        .await
        .unwrap();
    assert_eq!(
        read,
        Payload {
            ok: true,
            label: "catalog".to_owned(),
        }
    );

    let updated: Payload = client
        .mutate_json(
            Method::Put,
            "/api/v1/workspaces/ws-1",
            &Payload {
                ok: true,
                label: "updated".to_owned(),
            },
            Some("csrf_token-123"),
        )
        .await
        .unwrap();
    assert_eq!(updated.label, "updated");

    let empty: Option<Payload> = client
        .delete_json("/api/v1/tokens/tok-1", Some("csrf_token-123"))
        .await
        .unwrap();
    assert_eq!(empty, None);

    let requests = client.transport().take_requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[0].method, Method::Get);
    assert_eq!(requests[0].path, "/api/v1/catalog/sessions");
    assert_eq!(requests[0].query.as_deref(), Some("after=cursor-1"));
    assert_eq!(requests[0].csrf_token, None);

    assert_eq!(requests[1].method, Method::Put);
    assert_eq!(requests[1].csrf_token.as_deref(), Some("csrf_token-123"));
    assert!(
        !format!("{:?}", requests[1]).contains("csrf_token-123"),
        "CSRF token must never appear in Debug output"
    );

    assert_eq!(requests[2].method, Method::Delete);
    assert_eq!(client.transport().take_failures(), Vec::new());
}

#[tokio::test]
async fn status_codes_map_and_report_failures() {
    let cases = [
        (401, ApiClientError::Unauthenticated, false),
        (403, ApiClientError::Forbidden, false),
        (404, ApiClientError::NotFound, true),
        (409, ApiClientError::Conflict, true),
        (410, ApiClientError::RuntimeUnavailable, true),
        (501, ApiClientError::Unsupported, false),
        (400, ApiClientError::InvalidStatus(400), true),
        (413, ApiClientError::InvalidStatus(413), true),
        (422, ApiClientError::InvalidStatus(422), true),
        (503, ApiClientError::Http { status: 503 }, true),
    ];

    let transport = MockTransport::default();
    for (status, _, _) in &cases {
        transport.push_response(Ok(ApiResponse {
            status: *status,
            body: format!("error {status}"),
        }));
    }
    let client = ApiClient::new(transport);

    for (status, expected, expected_reported) in &cases {
        let err = client
            .get_json::<serde_json::Value>("/api/v1/browser/me")
            .await
            .unwrap_err();
        assert_eq!(err, *expected);
        assert_eq!(err.status(), Some(*status));
        assert_eq!(err.is_reported(), *expected_reported);
    }

    let failures = client.transport().take_failures();
    assert_eq!(failures.len(), cases.len());
    for ((status, _, expected_reported), recorded) in cases.into_iter().zip(failures) {
        assert_eq!(recorded.method, Method::Get);
        assert_eq!(recorded.url, "/api/v1/browser/me");
        assert_eq!(recorded.kind, "server");
        assert_eq!(recorded.status, Some(status));
        assert_eq!(
            recorded.body.as_deref(),
            Some(format!("error {status}").as_str())
        );
        assert_eq!(recorded.is_reported, expected_reported);
    }
}

#[tokio::test]
async fn transport_and_decode_errors_are_reported() {
    let transport = MockTransport::default();
    transport.push_response(Err(ApiClientError::Transport(
        "connection reset".to_owned(),
    )));
    transport.push_response(Ok(ApiResponse {
        status: 200,
        body: "{not json".to_owned(),
    }));
    let client = ApiClient::new(transport);

    let net_err = client
        .get_json::<serde_json::Value>("/api/v1/workspaces")
        .await
        .unwrap_err();
    assert!(matches!(net_err, ApiClientError::Transport(_)));

    let decode_err = client
        .get_json::<serde_json::Value>("/api/v1/workspaces?page=2")
        .await
        .unwrap_err();
    assert!(matches!(decode_err, ApiClientError::Decode(_)));

    let failures = client.transport().take_failures();
    assert_eq!(failures.len(), 2);
    assert_eq!(failures[0].kind, "transport");
    assert_eq!(failures[0].url, "/api/v1/workspaces");
    assert_eq!(failures[0].body, None);

    assert_eq!(failures[1].kind, "local");
    assert_eq!(failures[1].url, "/api/v1/workspaces?page=2");
    assert_eq!(failures[1].body.as_deref(), Some("{not json"));
}

#[test]
fn validated_requests_enforce_same_origin_and_csrf_rules() {
    for bad in [
        "https://other.example/api/v1/sessions",
        "//other.example/api/v1/sessions",
        "/api/v1/\\other",
        "/api/v1/me#fragment",
        "/api/v1/me\n",
    ] {
        assert!(matches!(
            ApiRequest::validated(Method::Get, bad, None, None, false),
            Err(ApiClientError::Request(_))
        ));
    }
    assert_eq!(
        ApiRequest::validated(Method::Post, "/api/v1/sessions", None, None, true),
        Err(ApiClientError::Unauthenticated)
    );
    assert_eq!(
        ApiRequest::validated(
            Method::Post,
            "/api/v1/sessions",
            None,
            Some("bad token"),
            true
        ),
        Err(ApiClientError::Unauthenticated)
    );
    let request = ApiRequest::validated(
        Method::Post,
        "/api/v1/sessions?after=1",
        Some("{}".to_owned()),
        Some("valid_token-1"),
        true,
    )
    .unwrap();
    assert_eq!(request.path, "/api/v1/sessions");
    assert_eq!(request.query.as_deref(), Some("after=1"));
    assert_eq!(request.csrf_token.as_deref(), Some("valid_token-1"));
}

#[test]
fn bounded_body_enforces_limit_before_copy_and_normalizes_empty() {
    let mut body = BoundedBody::default();
    let mut copied = false;
    assert!(matches!(
        body.push(RESPONSE_LIMIT + 1, |_| copied = true),
        Err(ApiClientError::Decode(_))
    ));
    assert!(!copied);

    body.push(2, |target| target.copy_from_slice(b"{}"))
        .unwrap();
    assert!(matches!(
        body.push(RESPONSE_LIMIT - 1, |_| ()),
        Err(ApiClientError::Decode(_))
    ));
    assert_eq!(body.finish().unwrap(), "{}");
    assert_eq!(BoundedBody::default().finish().unwrap(), "null");

    let mut raw = BoundedBody::default();
    raw.push(4, |dst| dst.copy_from_slice(&[0xff, 0xfb, 0x90, 0x00]))
        .unwrap();
    assert_eq!(raw.into_bytes(), vec![0xff, 0xfb, 0x90, 0x00]);
}

#[tokio::test]
async fn send_bytes_returns_binary_on_2xx_and_reports_utf8_error_on_non_2xx() {
    let transport = MockTransport::default();
    transport.push_bytes_response(Ok(ApiBytesResponse {
        status: 200,
        content_type: Some("audio/mpeg".to_owned()),
        body: vec![0xff, 0xfb, 0x90, 0x00],
    }));
    transport.push_bytes_response(Ok(ApiBytesResponse {
        status: 503,
        content_type: Some("application/json".to_owned()),
        body: br#"{"error":"service unavailable"}"#.to_vec(),
    }));
    let client = ApiClient::new(transport);

    let ok_req = ApiRequest::validated(
        Method::Post,
        "/api/v1/browser/voice/speak",
        Some(r#"{"text":"hi"}"#.to_owned()),
        Some("csrf-1"),
        true,
    )
    .unwrap();
    let audio = client.send_bytes(ok_req.clone()).await.unwrap();
    assert_eq!(audio.status, 200);
    assert_eq!(audio.content_type.as_deref(), Some("audio/mpeg"));
    assert_eq!(audio.body, vec![0xff, 0xfb, 0x90, 0x00]);

    let err = client.send_bytes(ok_req).await.unwrap_err();
    assert_eq!(err, ApiClientError::Http { status: 503 });
    let failures = client.transport().take_failures();
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].status, Some(503));
    assert_eq!(
        failures[0].body.as_deref(),
        Some(r#"{"error":"service unavailable"}"#)
    );
}

#[tokio::test]
async fn native_http_send_bytes_sets_accept_audio_csrf_and_enforces_size_limit() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        // First connection: valid audio response.
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut buf = vec![0u8; 4096];
        let n = stream.read(&mut buf).await.unwrap();
        let req_text = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
        assert!(req_text.contains("accept: audio/*"));
        assert!(req_text.contains("x-csrf-token: csrf_42"));
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: audio/mpeg\r\nContent-Length: 4\r\nConnection: close\r\n\r\nID3!",
            )
            .await
            .unwrap();
        drop(stream);

        // Second connection: oversized Content-Length (> 8 MiB).
        let (mut stream, _) = listener.accept().await.unwrap();
        let _ = stream.read(&mut buf).await.unwrap();
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: audio/mpeg\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            RESPONSE_LIMIT + 1
        );
        stream.write_all(header.as_bytes()).await.unwrap();
    });

    let transport = HttpTransport::new(&format!("http://{addr}")).unwrap();
    let req = ApiRequest::validated(
        Method::Post,
        "/api/v1/browser/voice/speak",
        Some(r#"{"text":"hello"}"#.to_owned()),
        Some("csrf_42"),
        true,
    )
    .unwrap();
    let res = transport.send_bytes(req.clone()).await.unwrap();
    assert_eq!(res.status, 200);
    assert_eq!(res.content_type.as_deref(), Some("audio/mpeg"));
    assert_eq!(res.body, b"ID3!");

    let oversized = transport.send_bytes(req).await.unwrap_err();
    assert!(matches!(oversized, ApiClientError::Decode(_)));
    server.await.unwrap();
}
