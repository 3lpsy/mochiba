use crate::{ApiBytesResponse, ApiClientError, ApiFailure, ApiRequest, ApiResponse};

/// Carries one request to whatever answers it: HTTP or an in-memory test double.
pub trait Transport {
    fn send(
        &self,
        request: ApiRequest,
    ) -> impl Future<Output = Result<ApiResponse, ApiClientError>>;

    /// Carries one request expecting a bounded binary response body.
    fn send_bytes(
        &self,
        _request: ApiRequest,
    ) -> impl Future<Output = Result<ApiBytesResponse, ApiClientError>> {
        std::future::ready(Err(ApiClientError::Request(
            "binary responses unsupported by transport",
        )))
    }

    /// Hears every failed call once, after the error is known. Telemetry reports it;
    /// the default ignores it.
    fn report(&self, _failure: &ApiFailure<'_>) {}
}
