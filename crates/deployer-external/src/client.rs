use crate::ExternalDeployConfig;
use deployer::DeployError;
use reqwest::{
    Client, Method, Response,
    header::{AUTHORIZATION, HeaderMap, HeaderName, HeaderValue},
};
use serde::{Serialize, de::DeserializeOwned};
use std::{path::Path, time::Duration};
use tokio::io::AsyncReadExt as _;
use url::Url;
use zeroize::Zeroizing;

const MAX_CA_FILE_BYTES: u64 = 1_048_576;
const MAX_CLIENT_TLS_FILE_BYTES: u64 = 262_144;
const MAX_TOKEN_FILE_BYTES: u64 = 65_536;
const MAX_RESPONSE_BYTES: usize = 1_048_576;
const MAX_CONNECT_TIMEOUT_SECS: u64 = 10;

pub(crate) struct BridgeClient {
    base: Url,
    http: Client,
}

impl BridgeClient {
    /// Build a request-time HTTP client, re-reading bearer token and TLS files for zero-restart rotation.
    pub(crate) async fn connect(config: &ExternalDeployConfig) -> Result<Self, DeployError> {
        config.ensure_valid_for_request()?;
        let auth_header = read_bearer_header(&config.token_file).await?;
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, auth_header);

        let connect_timeout =
            Duration::from_secs(config.timeout_secs.min(MAX_CONNECT_TIMEOUT_SECS));
        let request_timeout = Duration::from_secs(config.timeout_secs);
        let mut builder = Client::builder()
            .no_proxy()
            .default_headers(headers)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(connect_timeout)
            .timeout(request_timeout);

        #[cfg(test)]
        let skip_tls_pin = config.is_test_loopback_http();
        #[cfg(not(test))]
        let skip_tls_pin = false;

        if !skip_tls_pin {
            let ca_bytes = read_bounded_file(&config.ca_file, MAX_CA_FILE_BYTES).await?;
            let roots = reqwest::Certificate::from_pem_bundle(&ca_bytes)
                .map_err(|_| DeployError::Invalid)?;
            if roots.is_empty() {
                return Err(DeployError::Invalid);
            }
            // Pin exclusively to the configured CA bundle with HTTPS enforced.
            builder = builder.https_only(true).tls_built_in_root_certs(false);
            for root in roots {
                builder = builder.add_root_certificate(root);
            }
            if let (Some(cert_path), Some(key_path)) =
                (&config.client_cert_file, &config.client_key_file)
            {
                let identity = read_client_identity(cert_path, key_path).await?;
                builder = builder.identity(identity);
            }
        }

        let http = builder.build().map_err(|_| DeployError::Invalid)?;
        Ok(Self {
            base: config.endpoint.clone(),
            http,
        })
    }

    pub(crate) async fn send_json<B: Serialize + Sync>(
        &self,
        method: Method,
        segments: &[&str],
        extra_header: Option<(HeaderName, HeaderValue)>,
        body: &B,
    ) -> Result<Response, DeployError> {
        let url = build_endpoint_url(&self.base, segments, None)?;
        let mut request = self.http.request(method, url).json(body);
        if let Some((name, value)) = extra_header {
            request = request.header(name, value);
        }
        request.send().await.map_err(|_| DeployError::Unavailable)
    }

    pub(crate) async fn send_empty(
        &self,
        method: Method,
        segments: &[&str],
        query: Option<(&str, &str)>,
    ) -> Result<Response, DeployError> {
        let url = build_endpoint_url(&self.base, segments, query)?;
        self.http
            .request(method, url)
            .send()
            .await
            .map_err(|_| DeployError::Unavailable)
    }

    pub(crate) async fn read_bounded_json<T: DeserializeOwned>(
        mut response: Response,
    ) -> Result<T, DeployError> {
        if response
            .content_length()
            .is_some_and(|len| len > MAX_RESPONSE_BYTES as u64)
        {
            return Err(DeployError::Unavailable);
        }
        let mut body = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| DeployError::Unavailable)?
        {
            if body.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
                return Err(DeployError::Unavailable);
            }
            body.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&body).map_err(|_| DeployError::Unavailable)
    }
}

pub(crate) fn build_endpoint_url(
    base: &Url,
    segments: &[&str],
    query: Option<(&str, &str)>,
) -> Result<Url, DeployError> {
    let mut url = base.clone();
    {
        let mut path = url.path_segments_mut().map_err(|()| DeployError::Invalid)?;
        path.pop_if_empty();
        path.extend(segments);
    }
    if let Some((key, value)) = query {
        url.query_pairs_mut().append_pair(key, value);
    }
    Ok(url)
}

async fn read_bearer_header(path: &Path) -> Result<HeaderValue, DeployError> {
    let raw_bytes = read_bounded_file(path, MAX_TOKEN_FILE_BYTES).await?;
    let raw_text = std::str::from_utf8(&raw_bytes).map_err(|_| DeployError::Invalid)?;
    let token = raw_text.trim();
    if token.is_empty() || !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(DeployError::Invalid);
    }
    let header_text = Zeroizing::new(format!("Bearer {token}"));
    let mut header = HeaderValue::from_str(&header_text).map_err(|_| DeployError::Invalid)?;
    header.set_sensitive(true);
    Ok(header)
}

async fn read_client_identity(
    cert_path: &Path,
    key_path: &Path,
) -> Result<reqwest::Identity, DeployError> {
    let cert_bytes = read_bounded_file(cert_path, MAX_CLIENT_TLS_FILE_BYTES).await?;
    let key_bytes = read_bounded_file(key_path, MAX_CLIENT_TLS_FILE_BYTES).await?;
    let mut combined = Zeroizing::new(Vec::with_capacity(cert_bytes.len() + key_bytes.len() + 1));
    combined.extend_from_slice(&cert_bytes);
    if !combined.ends_with(b"\n") {
        combined.push(b'\n');
    }
    combined.extend_from_slice(&key_bytes);
    reqwest::Identity::from_pem(&combined).map_err(|_| DeployError::Invalid)
}

async fn read_bounded_file(path: &Path, limit: u64) -> Result<Zeroizing<Vec<u8>>, DeployError> {
    let file = tokio::fs::File::open(path)
        .await
        .map_err(|_| DeployError::Unavailable)?;
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| DeployError::Unavailable)?;
    if bytes.is_empty() || bytes.len() as u64 > limit {
        return Err(DeployError::Invalid);
    }
    Ok(bytes)
}
