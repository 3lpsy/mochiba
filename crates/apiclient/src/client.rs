use serde::{Serialize, de::DeserializeOwned};

use crate::failure::Sent;
use crate::{ApiBytesResponse, ApiClientError, ApiRequest, HttpTransport, Method, Transport};

/// Typed client of one Gatehouse server over a pluggable [`Transport`].
#[derive(Clone, Debug)]
pub struct ApiClient<T = HttpTransport> {
    transport: T,
}

impl<T: Transport> ApiClient<T> {
    pub const fn new(transport: T) -> Self {
        Self { transport }
    }

    pub const fn transport(&self) -> &T {
        &self.transport
    }

    /// Sends a prebuilt [`ApiRequest`], mapping non-2xx statuses and reporting failures.
    pub async fn send_raw(&self, request: ApiRequest) -> Result<String, ApiClientError> {
        let (_, body) = self.execute(request).await?;
        Ok(body)
    }

    /// Sends a prebuilt [`ApiRequest`] expecting a binary body, reporting non-2xx and transport errors.
    pub async fn send_bytes(
        &self,
        request: ApiRequest,
    ) -> Result<ApiBytesResponse, ApiClientError> {
        let sent = Sent::of(&request);
        let response = match self.transport.send_bytes(request).await {
            Ok(response) => response,
            Err(error) => return Err(self.failed(&sent, error, None)),
        };
        if (200..=299).contains(&response.status) {
            return Ok(response);
        }
        let error = ApiClientError::from_status(response.status);
        let error_text = String::from_utf8_lossy(&response.body);
        Err(self.failed(&sent, error, Some(error_text.as_ref())))
    }

    /// Sends a prebuilt [`ApiRequest`] and decodes the JSON response body.
    pub async fn send_json<R: DeserializeOwned>(
        &self,
        request: ApiRequest,
    ) -> Result<R, ApiClientError> {
        let (sent, body) = self.execute(request).await?;
        let normalized = if body.is_empty() { "null" } else { &body };
        serde_json::from_str(normalized).map_err(|error| {
            self.failed(
                &sent,
                ApiClientError::Decode(error.to_string()),
                Some(normalized),
            )
        })
    }

    /// Sends a GET request to `path` (which may include `?query`) and decodes the JSON response.
    pub async fn get_json<R: DeserializeOwned>(&self, path: &str) -> Result<R, ApiClientError> {
        let request = ApiRequest::validated(Method::Get, path, None, None, false)?;
        self.send_json(request).await
    }

    /// Sends a mutating JSON request (`POST`, `PUT`, `PATCH`) with an optional CSRF token.
    pub async fn mutate_json<B: Serialize, R: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: &B,
        csrf_token: Option<&str>,
    ) -> Result<R, ApiClientError> {
        let serialized = serde_json::to_string(body)
            .map_err(|_| ApiClientError::Request("request body could not be serialized as JSON"))?;
        let request = ApiRequest::validated(
            method,
            path,
            Some(serialized),
            csrf_token,
            csrf_token.is_some(),
        )?;
        self.send_json(request).await
    }

    /// Sends a DELETE request with an optional CSRF token and decodes the JSON response.
    pub async fn delete_json<R: DeserializeOwned>(
        &self,
        path: &str,
        csrf_token: Option<&str>,
    ) -> Result<R, ApiClientError> {
        let request =
            ApiRequest::validated(Method::Delete, path, None, csrf_token, csrf_token.is_some())?;
        self.send_json(request).await
    }

    async fn execute(&self, request: ApiRequest) -> Result<(Sent, String), ApiClientError> {
        let sent = Sent::of(&request);
        let response = match self.transport.send(request).await {
            Ok(response) => response,
            Err(error) => return Err(self.failed(&sent, error, None)),
        };
        if (200..=299).contains(&response.status) {
            return Ok((sent, response.body));
        }
        let error = ApiClientError::from_status(response.status);
        Err(self.failed(&sent, error, Some(&response.body)))
    }

    fn failed(&self, sent: &Sent, error: ApiClientError, body: Option<&str>) -> ApiClientError {
        self.transport.report(&sent.failure(&error, body));
        error
    }
}
