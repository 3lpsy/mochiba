use crate::ApiError;
use reqwest::{Method, StatusCode};
use serde_json::Value;
use std::{path::Path, time::Duration};
use zeroize::Zeroizing;

pub struct Client {
    http: reqwest::Client,
    base: url::Url,
    token: Option<Zeroizing<String>>,
}
impl Client {
    pub fn new(endpoint: &str, ca: Option<&Path>, timeout: Duration) -> Result<Self, ApiError> {
        let base = url::Url::parse(endpoint).map_err(|_| ApiError::Invalid("invalid API URL"))?;
        if !matches!(base.scheme(), "http" | "https")
            || base.host_str().is_none()
            || !base.username().is_empty()
            || base.password().is_some()
            || base.path() != "/"
            || base.query().is_some()
            || base.fragment().is_some()
        {
            return Err(ApiError::Invalid(
                "API URL must be an HTTP(S) origin without credentials, path, or query",
            ));
        }
        let mut builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(timeout);
        if let Some(path) = ca {
            let pem = crate::session::read_file(path, 65536, false)?;
            let certs = reqwest::Certificate::from_pem_bundle(pem.as_bytes())
                .map_err(|_| ApiError::Invalid("invalid API CA certificate"))?;
            if certs.is_empty() {
                return Err(ApiError::Invalid("API CA certificate is empty"));
            }
            for cert in certs {
                builder = builder.add_root_certificate(cert);
            }
        }
        Ok(Self {
            http: builder
                .build()
                .map_err(|error| ApiError::Transport(error.without_url()))?,
            base,
            token: None,
        })
    }
    pub fn origin(&self) -> String {
        self.base.origin().ascii_serialization()
    }
    pub fn authenticate(&mut self, token: Zeroizing<String>) -> Result<(), ApiError> {
        if !(32..=256).contains(&token.len()) || !token.bytes().all(|c| c.is_ascii_graphic()) {
            return Err(ApiError::Invalid("invalid API token"));
        }
        self.token = Some(token);
        Ok(())
    }
    pub(crate) fn token(&self) -> Result<&str, ApiError> {
        self.token
            .as_deref()
            .map(String::as_str)
            .ok_or(ApiError::Invalid("run gatehouse api login first"))
    }
    pub async fn request(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, ApiError> {
        if !(path.starts_with("/api/v1/") || path == "/health")
            || path.contains('\\')
            || path.contains('#')
        {
            return Err(ApiError::Invalid("request path must stay under /api/v1/"));
        }
        let url = self
            .base
            .join(path)
            .map_err(|_| ApiError::Invalid("invalid request path"))?;
        if url.origin() != self.base.origin()
            || !(url.path().starts_with("/api/v1/") || url.path() == "/health")
        {
            return Err(ApiError::Invalid("request path escapes the API origin"));
        }
        let mut request = self.http.request(method, url);
        if let Some(token) = &self.token {
            request = request.bearer_auth(token.as_str());
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        let mut response = request
            .send()
            .await
            .map_err(|error| ApiError::Transport(error.without_url()))?;
        let status = response.status();
        if !status.is_success() {
            let reason = match status {
                StatusCode::UNAUTHORIZED => {
                    "authentication expired or invalid; run gatehouse api login"
                }
                StatusCode::FORBIDDEN => "access denied for this account or resource",
                StatusCode::NOT_FOUND => "resource not found or unavailable to this account",
                StatusCode::CONFLICT => {
                    "resource changed; retrieve its current revision before retrying"
                }
                StatusCode::BAD_REQUEST => "request validation failed",
                StatusCode::UNPROCESSABLE_ENTITY => {
                    "request JSON does not match the endpoint schema; check field types and enum values"
                }
                _ => "request failed; check the server logs",
            };
            return Err(ApiError::Http {
                status: status.as_u16(),
                reason,
            });
        }
        let mut bytes = Zeroizing::new(Vec::new());
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| ApiError::Transport(error.without_url()))?
        {
            if bytes.len() + chunk.len() > 4 * 1024 * 1024 {
                return Err(ApiError::Invalid(
                    "API response exceeds 4 MiB; request a smaller page",
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        if bytes.is_empty() {
            return Ok(Value::Null);
        }
        Ok(serde_json::from_slice(&bytes)?)
    }
    pub(crate) async fn wait(&self, seconds: u64) -> Result<(), ApiError> {
        let until = tokio::time::Instant::now() + Duration::from_secs(seconds);
        loop {
            match tokio::time::timeout_at(until, self.request(Method::GET, "/health", None)).await {
                Ok(Ok(_)) => return Ok(()),
                Ok(Err(error)) if tokio::time::Instant::now() >= until => return Err(error),
                Err(_) => return Err(ApiError::Invalid("Gatehouse readiness timed out")),
                _ => tokio::time::sleep(Duration::from_millis(200)).await,
            }
        }
    }
}
