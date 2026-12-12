use mochiba_apiclient::{
    ApiBytesResponse, ApiClientError, ApiFailure, ApiRequest, ApiResponse, Transport,
};

/// Maximum characters of a server error body attached to a browser telemetry event.
const SERVER_BODY_LIMIT: usize = 4096;

/// Same-origin browser transport with structured logging/RUM failure reporting.
#[derive(Clone, Debug)]
pub struct WebTransport {
    http: Http,
}

impl WebTransport {
    pub const fn same_origin() -> Self {
        Self {
            http: Http::same_origin(),
        }
    }
}

impl Transport for WebTransport {
    async fn send(&self, request: ApiRequest) -> Result<ApiResponse, ApiClientError> {
        self.http.send(request).await
    }

    async fn send_bytes(&self, request: ApiRequest) -> Result<ApiBytesResponse, ApiClientError> {
        self.http.send_bytes(request).await
    }

    fn report(&self, failure: &ApiFailure<'_>) {
        report_failure(failure);
    }
}

/// Reports an API failure through browser logging; skips 401/403 auth transitions.
pub(crate) fn report_failure(failure: &ApiFailure<'_>) {
    if !failure.error.is_reported() {
        return;
    }
    let method = failure.method.as_str();
    let url = failure.url();
    if let Some(status) = failure.error.status() {
        let body: String = failure
            .body
            .unwrap_or_default()
            .chars()
            .take(SERVER_BODY_LIMIT)
            .collect();
        gatehouse_webui_logging::error!(
            target: "mochiba_webui_provider_api::server",
            error_kind = "server",
            http_status = status,
            http_method = method,
            url = url.as_str(),
            server_error = body.as_str(),
            "{method} {url} failed with HTTP {status}: {body}"
        );
        return;
    }
    match failure.error {
        ApiClientError::Transport(message) => {
            gatehouse_webui_logging::error!(
                target: "mochiba_webui_provider_api::transport",
                error_kind = "transport",
                http_method = method,
                url = url.as_str(),
                "{method} {url} got no answer: {message}"
            );
        }
        ApiClientError::Decode(message) => {
            gatehouse_webui_logging::error!(
                target: "mochiba_webui_provider_api::decode",
                http_method = method,
                url = url.as_str(),
                "{method} {url} returned a body the client cannot decode: {message}"
            );
        }
        ApiClientError::Request(message) => {
            gatehouse_webui_logging::error!(
                target: "mochiba_webui_provider_api::request",
                http_method = method,
                url = url.as_str(),
                "{method} {url} refused locally: {message}"
            );
        }
        ApiClientError::BrowserRequired
        | ApiClientError::Unauthenticated
        | ApiClientError::Forbidden
        | ApiClientError::NotFound
        | ApiClientError::Conflict
        | ApiClientError::RuntimeUnavailable
        | ApiClientError::Unsupported
        | ApiClientError::InvalidStatus(_)
        | ApiClientError::Http { .. } => {}
    }
}

#[cfg(target_arch = "wasm32")]
use mochiba_apiclient::HttpTransport as Http;

/// Host build stub so `--workspace` clippy and pure-logic tests compile outside a browser.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug)]
struct Http;

#[cfg(not(target_arch = "wasm32"))]
impl Http {
    const fn same_origin() -> Self {
        Self
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Transport for Http {
    fn send(
        &self,
        _request: ApiRequest,
    ) -> impl Future<Output = Result<ApiResponse, ApiClientError>> {
        std::future::ready(Err(ApiClientError::BrowserRequired))
    }

    fn send_bytes(
        &self,
        _request: ApiRequest,
    ) -> impl Future<Output = Result<ApiBytesResponse, ApiClientError>> {
        std::future::ready(Err(ApiClientError::BrowserRequired))
    }
}
