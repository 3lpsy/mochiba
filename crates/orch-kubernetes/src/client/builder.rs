use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use orch_runtime::{RuntimeError, SecretString};
use reqwest::Client;
use rustls::ClientConfig;
use tokio::io::AsyncReadExt as _;
use url::Url;
use zeroize::Zeroizing;

use super::http::K8sClient;
use super::types::build_tls_config;

const MAX_TOKEN_BYTES: u64 = 65_536;
const MAX_CA_BYTES: u64 = 1_048_576;
const API_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

impl K8sClient {
    pub(crate) fn new(
        api_url: Url,
        namespace: String,
        token_file: PathBuf,
        ca_file: &Path,
    ) -> Result<Self, RuntimeError> {
        let ca_bytes = read_bounded_file(ca_file, MAX_CA_BYTES, "kubernetes.ca_file")?;
        if ca_bytes.is_empty() {
            return Err(RuntimeError::invalid(
                "kubernetes.ca_file",
                "CA bundle must not be empty",
            ));
        }
        let reqwest_certs = reqwest::Certificate::from_pem_bundle(&ca_bytes)
            .map_err(|_| RuntimeError::invalid("kubernetes.ca_file", "invalid PEM certificate"))?;
        if reqwest_certs.is_empty() {
            return Err(RuntimeError::invalid(
                "kubernetes.ca_file",
                "contains no CA certificates",
            ));
        }
        let tls_config = build_tls_config(&ca_bytes)?;
        let http = build_https_client(&reqwest_certs, Some(API_REQUEST_TIMEOUT))?;
        let stream_http = build_https_client(&reqwest_certs, None)?;
        Ok(Self {
            http,
            stream_http,
            api_url,
            namespace,
            token_file,
            tls_config: Some(Arc::new(tls_config)),
        })
    }

    #[cfg(test)]
    pub(crate) fn new_insecure_for_test(
        api_url: Url,
        namespace: String,
        token_file: PathBuf,
    ) -> Result<Self, RuntimeError> {
        let http = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(API_REQUEST_TIMEOUT)
            .build()
            .map_err(|_| RuntimeError::Backend("failed to build test HTTP client".into()))?;
        let stream_http = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(API_REQUEST_TIMEOUT)
            .build()
            .map_err(|_| RuntimeError::Backend("failed to build test stream client".into()))?;
        Ok(Self {
            http,
            stream_http,
            api_url,
            namespace,
            token_file,
            tls_config: None,
        })
    }

    /// Re-read the projected `ServiceAccount` token from disk on each call to support rotation.
    pub(crate) async fn read_bearer_token(&self) -> Result<SecretString, RuntimeError> {
        let file = tokio::fs::File::open(&self.token_file)
            .await
            .map_err(|error| RuntimeError::io("read Kubernetes bearer token", error))?;
        let mut raw_bytes = Zeroizing::new(Vec::new());
        file.take(MAX_TOKEN_BYTES + 1)
            .read_to_end(&mut raw_bytes)
            .await
            .map_err(|error| RuntimeError::io("read Kubernetes bearer token", error))?;
        if raw_bytes.len() as u64 > MAX_TOKEN_BYTES {
            return Err(RuntimeError::invalid(
                "kubernetes.token_file",
                "bearer token exceeds size limit",
            ));
        }
        let raw_text = Zeroizing::new(String::from_utf8(std::mem::take(&mut *raw_bytes)).map_err(
            |_| RuntimeError::invalid("kubernetes.token_file", "bearer token must be UTF-8"),
        )?);
        let token = raw_text.trim();
        if token.is_empty() || !token.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(RuntimeError::invalid(
                "kubernetes.token_file",
                "bearer token is empty or contains invalid characters",
            ));
        }
        Ok(SecretString::new(token.to_owned()))
    }

    pub(crate) fn api_url(&self) -> &Url {
        &self.api_url
    }

    pub(crate) fn namespace(&self) -> &str {
        &self.namespace
    }

    pub(crate) fn tls_config(&self) -> Option<Arc<ClientConfig>> {
        self.tls_config.clone()
    }
}

fn build_https_client(
    certs: &[reqwest::Certificate],
    total_timeout: Option<Duration>,
) -> Result<Client, RuntimeError> {
    // Pin exclusively to the configured cluster CA bundle rather than system/WebPKI roots.
    let mut builder = Client::builder()
        .https_only(true)
        .tls_built_in_root_certs(false)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(API_REQUEST_TIMEOUT);
    if let Some(timeout) = total_timeout {
        builder = builder.timeout(timeout);
    }
    for cert in certs {
        builder = builder.add_root_certificate(cert.clone());
    }
    builder
        .build()
        .map_err(|_| RuntimeError::Backend("failed to initialize Kubernetes HTTP client".into()))
}

fn read_bounded_file(
    path: &Path,
    limit: u64,
    field: &'static str,
) -> Result<Zeroizing<Vec<u8>>, RuntimeError> {
    let file = File::open(path)
        .map_err(|error| RuntimeError::io("read Kubernetes configuration file", error))?;
    let mut buffer = Zeroizing::new(Vec::new());
    file.take(limit + 1)
        .read_to_end(&mut buffer)
        .map_err(|error| RuntimeError::io("read Kubernetes configuration file", error))?;
    if buffer.len() as u64 > limit {
        return Err(RuntimeError::invalid(field, "file exceeds size limit"));
    }
    Ok(buffer)
}
