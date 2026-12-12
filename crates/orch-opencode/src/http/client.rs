use std::net::SocketAddr;
use std::time::Duration;

use orch_driver::DriverError;
use reqwest::{Method, RequestBuilder, Response, StatusCode};
use url::Url;

use super::body::read_body;
use crate::auth::BasicCredentials;
use crate::error;

pub(crate) struct OpenCodeHttp {
    pub(super) client: reqwest::Client,
    pub(super) base_url: Url,
    pub(super) credentials: BasicCredentials,
    pub(super) request_timeout: Duration,
    pub(crate) is_permission_update_supported: std::sync::atomic::AtomicBool,
}

impl OpenCodeHttp {
    pub(crate) fn new(
        address: SocketAddr,
        credentials: BasicCredentials,
        request_timeout: Duration,
    ) -> Result<Self, DriverError> {
        if !address.ip().is_loopback() || address.port() == 0 {
            return Err(error::protocol(
                "runtime returned a non-loopback OpenCode endpoint",
            ));
        }
        let base_url = Url::parse(&format!("http://{address}/"))
            .map_err(|_| error::protocol("runtime returned an invalid OpenCode endpoint"))?;
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(request_timeout)
            .user_agent("gatehouse-orch-opencode")
            .build()
            .map_err(|_| error::protocol("could not build the OpenCode HTTP client"))?;
        Ok(Self {
            client,
            base_url,
            credentials,
            request_timeout,
            is_permission_update_supported: std::sync::atomic::AtomicBool::new(false),
        })
    }

    pub(super) fn url(&self, segments: &[&str]) -> Result<Url, DriverError> {
        let mut url = self.base_url.clone();
        url.path_segments_mut()
            .map_err(|()| error::protocol("OpenCode endpoint cannot contain path segments"))?
            .extend(segments);
        Ok(url)
    }

    pub(super) fn request(&self, method: Method, url: Url) -> RequestBuilder {
        self.client.request(method, url).basic_auth(
            self.credentials.username(),
            Some(self.credentials.password()),
        )
    }

    pub(super) async fn bounded(
        &self,
        request: RequestBuilder,
        expected: &[StatusCode],
        limit: usize,
        operation: &'static str,
    ) -> Result<Vec<u8>, DriverError> {
        let response = self.response(request, operation).await?;
        if !expected.contains(&response.status()) {
            return Err(error::protocol(format!(
                "OpenCode {operation} returned HTTP {}",
                response.status().as_u16()
            )));
        }
        tokio::time::timeout(self.request_timeout, read_body(response, limit))
            .await
            .map_err(|_| error::request_timeout(operation))?
    }

    pub(super) async fn empty(
        &self,
        request: RequestBuilder,
        expected: &[StatusCode],
        operation: &'static str,
    ) -> Result<(), DriverError> {
        let response = self.response(request, operation).await?;
        if !expected.contains(&response.status()) {
            return Err(error::protocol(format!(
                "OpenCode {operation} returned HTTP {}",
                response.status().as_u16()
            )));
        }
        Ok(())
    }

    pub(super) async fn response(
        &self,
        request: RequestBuilder,
        operation: &'static str,
    ) -> Result<Response, DriverError> {
        // One client span per request to the agent's server, ended when its headers arrive.
        let sent = async {
            let response = tokio::time::timeout(self.request_timeout, request.send())
                .await
                .map_err(|_| error::request_timeout(operation))?
                .map_err(|_| error::http(operation))?;
            gatehouse_trace_context::note_status(response.status().as_u16());
            Ok(response)
        };
        gatehouse_trace_context::operation_result(
            gatehouse_trace_context::Operation::AgentRequest,
            sent,
        )
        .await
    }
}
