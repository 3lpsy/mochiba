use mochiba_apiclient::{ApiClientError, ApiFailure, Method};

use crate::transport::report_failure;

#[test]
fn auth_transitions_are_not_reported_while_other_errors_are() {
    for status in [400, 404, 409, 410, 413, 422, 429, 500, 503] {
        let error = ApiClientError::from_status(status);
        assert!(error.is_reported(), "status {status} should be reported");
        let failure = ApiFailure {
            method: Method::Get,
            path: "/api/v1/catalog/sessions",
            query: None,
            error: &error,
            body: Some("backend unavailable"),
        };
        report_failure(&failure);
    }
    for status in [401, 403] {
        let error = ApiClientError::from_status(status);
        assert!(
            !error.is_reported(),
            "status {status} should not be reported"
        );
    }
}

#[test]
fn web_transport_delegates_send_bytes_to_browser_stub_on_host() {
    use mochiba_apiclient::{ApiRequest, Transport};
    use std::task::{Context, Poll, Waker};

    let transport = crate::WebTransport::same_origin();
    let req = ApiRequest::new(Method::Post, "/api/v1/browser/voice/speak");
    let mut fut = std::pin::pin!(transport.send_bytes(req));
    let mut cx = Context::from_waker(Waker::noop());
    assert_eq!(
        fut.as_mut().poll(&mut cx),
        Poll::Ready(Err(ApiClientError::BrowserRequired))
    );
}
