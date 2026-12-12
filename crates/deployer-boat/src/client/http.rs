use super::auth::{load_auth_header, load_ca_bundle};
use crate::{
    BoatDeployConfig,
    wire::{
        CreateSandboxRequest, RunCommandRequest, RunCommandResponse, Sandbox, SandboxListResponse,
    },
};
use deployer::DeployError;
use reqwest::{Client, Method, RequestBuilder, Response, StatusCode, header};
use serde::de::DeserializeOwned;
use std::{path::PathBuf, time::Duration};
use url::Url;
use zeroize::Zeroizing;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_RESPONSE_BYTES: usize = 2_097_152;
const DEFAULT_POLL_INITIAL_BACKOFF: Duration = Duration::from_millis(200);
const DEFAULT_POLL_MAX_BACKOFF: Duration = Duration::from_secs(2);
const DEFAULT_ROLLBACK_TIMEOUT: Duration = Duration::from_secs(30);

pub(crate) struct BoatClient {
    base: Url,
    http: Client,
    token_file: PathBuf,
    org: Option<String>,
    pub(crate) poll_initial_backoff: Duration,
    pub(crate) poll_max_backoff: Duration,
    pub(crate) rollback_timeout: Duration,
    pub(crate) ready_timeout: Duration,
}

impl BoatClient {
    /// Builds a hardened HTTPS-only client with redirect refusal and optional exclusive CA pinning.
    pub(crate) async fn connect(cfg: &BoatDeployConfig) -> Result<Self, DeployError> {
        let base = cfg.normalized_base_url()?;
        let mut builder = Client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT);

        if let Some(ca_path) = &cfg.ca_file {
            let roots = load_ca_bundle(ca_path).await?;
            builder = builder.tls_built_in_root_certs(false);
            for root in roots {
                builder = builder.add_root_certificate(root);
            }
        }

        let http = builder.build().map_err(|_| DeployError::Invalid)?;
        Ok(Self {
            base,
            http,
            token_file: cfg.token_file.clone(),
            org: cfg.org.clone(),
            poll_initial_backoff: DEFAULT_POLL_INITIAL_BACKOFF,
            poll_max_backoff: DEFAULT_POLL_MAX_BACKOFF,
            rollback_timeout: DEFAULT_ROLLBACK_TIMEOUT,
            ready_timeout: Duration::from_secs(cfg.ready_timeout_secs),
        })
    }

    #[cfg(test)]
    pub(crate) fn with_timings(
        mut self,
        poll_initial_backoff: Duration,
        poll_max_backoff: Duration,
        rollback_timeout: Duration,
        ready_timeout: Duration,
    ) -> Self {
        self.poll_initial_backoff = poll_initial_backoff;
        self.poll_max_backoff = poll_max_backoff;
        self.rollback_timeout = rollback_timeout;
        self.ready_timeout = ready_timeout;
        self
    }

    pub(crate) async fn create_sandbox(
        &self,
        body: &CreateSandboxRequest,
        idempotency_key: &str,
    ) -> Result<Sandbox, DeployError> {
        let req = self
            .prepare_request(Method::POST, "sandboxes", &[], Some(idempotency_key))
            .await?
            .json(body);
        let resp = req.send().await.map_err(|_| DeployError::Unavailable)?;
        Self::decode_json(resp).await
    }

    pub(crate) async fn get_sandbox(
        &self,
        sandbox_id: &str,
    ) -> Result<Option<Sandbox>, DeployError> {
        let req = self
            .prepare_request(Method::GET, &format!("sandboxes/{sandbox_id}"), &[], None)
            .await?;
        let resp = req.send().await.map_err(|_| DeployError::Unavailable)?;
        if resp.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        Self::decode_json(resp).await.map(Some)
    }

    pub(crate) async fn list_sandboxes_page(
        &self,
        limit: &str,
        cursor: Option<&str>,
    ) -> Result<SandboxListResponse, DeployError> {
        let mut query = vec![("limit", limit)];
        if let Some(cursor) = cursor {
            query.push(("cursor", cursor));
        }
        let req = self
            .prepare_request(Method::GET, "sandboxes", &query, None)
            .await?;
        let resp = req.send().await.map_err(|_| DeployError::Unavailable)?;
        Self::decode_json(resp).await
    }

    pub(crate) async fn run_command(
        &self,
        sandbox_id: &str,
        body: &RunCommandRequest,
    ) -> Result<RunCommandResponse, DeployError> {
        let payload = Zeroizing::new(serde_json::to_vec(body).map_err(|_| DeployError::Invalid)?);
        let req = self
            .prepare_request(
                Method::POST,
                &format!("sandboxes/{sandbox_id}/commands"),
                &[],
                None,
            )
            .await?
            .header(header::CONTENT_TYPE, "application/json")
            .body(payload.as_slice().to_vec());
        let resp = req.send().await.map_err(|_| DeployError::Unavailable)?;
        drop(payload);
        let resp = Self::check_status(resp)?;
        let bytes = Self::read_bounded_bytes(resp).await?;
        if bytes.iter().all(u8::is_ascii_whitespace) {
            return Ok(RunCommandResponse::default());
        }
        serde_json::from_slice(&bytes).map_err(|_| DeployError::Unavailable)
    }

    /// Sends `POST /sandboxes/{id}/stop`, treating `404` and `409` as already stopped.
    pub(crate) async fn stop_sandbox(&self, sandbox_id: &str) -> Result<(), DeployError> {
        let req = self
            .prepare_request(
                Method::POST,
                &format!("sandboxes/{sandbox_id}/stop"),
                &[],
                None,
            )
            .await?;
        let resp = req.send().await.map_err(|_| DeployError::Unavailable)?;
        if matches!(resp.status(), StatusCode::NOT_FOUND | StatusCode::CONFLICT) {
            return Ok(());
        }
        Self::check_status(resp)?;
        Ok(())
    }

    /// Sends `DELETE /sandboxes/{id}`, returning `true` when `2xx` requires removal confirmation.
    pub(crate) async fn delete_sandbox(&self, sandbox_id: &str) -> Result<bool, DeployError> {
        let req = self
            .prepare_request(
                Method::DELETE,
                &format!("sandboxes/{sandbox_id}"),
                &[],
                None,
            )
            .await?;
        let resp = req.send().await.map_err(|_| DeployError::Unavailable)?;
        if resp.status() == StatusCode::NOT_FOUND {
            return Ok(false);
        }
        if resp.status() == StatusCode::CONFLICT {
            return Err(DeployError::Unavailable);
        }
        Self::check_status(resp)?;
        Ok(true)
    }

    async fn prepare_request(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        idempotency_key: Option<&str>,
    ) -> Result<RequestBuilder, DeployError> {
        let auth = load_auth_header(&self.token_file).await?;
        let url = self.base.join(path).map_err(|_| DeployError::Invalid)?;
        let mut req = self
            .http
            .request(method, url)
            .header(header::AUTHORIZATION, auth);
        if !query.is_empty() {
            req = req.query(query);
        }
        if let Some(org) = &self.org {
            req = req.header("x-boat-org", org);
        }
        if let Some(key) = idempotency_key {
            req = req.header("Idempotency-Key", key);
        }
        Ok(req)
    }

    fn check_status(response: Response) -> Result<Response, DeployError> {
        if response.status().is_success() {
            Ok(response)
        } else if response.status() == StatusCode::CONFLICT {
            Err(DeployError::Conflict)
        } else {
            Err(DeployError::Unavailable)
        }
    }

    async fn read_bounded_bytes(mut response: Response) -> Result<Vec<u8>, DeployError> {
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| DeployError::Unavailable)?
        {
            if bytes.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
                return Err(DeployError::Unavailable);
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }

    async fn decode_json<T: DeserializeOwned>(response: Response) -> Result<T, DeployError> {
        let response = Self::check_status(response)?;
        let bytes = Self::read_bounded_bytes(response).await?;
        serde_json::from_slice(&bytes).map_err(|_| DeployError::Unavailable)
    }
}
