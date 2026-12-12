use std::pin::Pin;
use std::rc::Rc;

use mochiba_apiclient::{
    ApiBytesResponse, ApiClientError, ApiFailure, ApiRequest, ApiResponse, Transport,
};

type TransportFuture<'a> = Pin<Box<dyn Future<Output = Result<ApiResponse, ApiClientError>> + 'a>>;
type BytesTransportFuture<'a> =
    Pin<Box<dyn Future<Output = Result<ApiBytesResponse, ApiClientError>> + 'a>>;

pub(crate) trait ErasedTransport {
    fn send_boxed(&self, request: ApiRequest) -> TransportFuture<'_>;
    fn send_bytes_boxed(&self, request: ApiRequest) -> BytesTransportFuture<'_>;
    fn report(&self, failure: &ApiFailure<'_>);
}

impl<T: Transport> ErasedTransport for T {
    fn send_boxed(&self, request: ApiRequest) -> TransportFuture<'_> {
        Box::pin(self.send(request))
    }

    fn send_bytes_boxed(&self, request: ApiRequest) -> BytesTransportFuture<'_> {
        Box::pin(self.send_bytes(request))
    }

    fn report(&self, failure: &ApiFailure<'_>) {
        Transport::report(self, failure);
    }
}

#[derive(Clone)]
pub(crate) struct SharedTransport(pub(crate) Rc<dyn ErasedTransport>);

impl Transport for SharedTransport {
    async fn send(&self, request: ApiRequest) -> Result<ApiResponse, ApiClientError> {
        self.0.send_boxed(request).await
    }

    async fn send_bytes(&self, request: ApiRequest) -> Result<ApiBytesResponse, ApiClientError> {
        self.0.send_bytes_boxed(request).await
    }

    fn report(&self, failure: &ApiFailure<'_>) {
        self.0.report(failure);
    }
}

pub(crate) struct DefaultTransport;

#[cfg(target_arch = "wasm32")]
impl Transport for DefaultTransport {
    async fn send(&self, request: ApiRequest) -> Result<ApiResponse, ApiClientError> {
        mochiba_apiclient::HttpTransport::same_origin()
            .send(request)
            .await
    }

    async fn send_bytes(&self, request: ApiRequest) -> Result<ApiBytesResponse, ApiClientError> {
        mochiba_apiclient::HttpTransport::same_origin()
            .send_bytes(request)
            .await
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Transport for DefaultTransport {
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
