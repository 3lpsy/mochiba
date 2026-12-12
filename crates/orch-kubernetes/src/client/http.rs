use std::path::PathBuf;
use std::sync::Arc;

use orch_runtime::RuntimeError;
use reqwest::{Client, Method, Response, StatusCode};
use rustls::ClientConfig;
use serde_json::Value;
use url::Url;

use super::types::{PodObject, SecretObject};
use crate::manifests::CONTAINER_NAME;

/// Scoped Kubernetes core/v1 HTTP client. Reads the SA bearer token on every request for rotation.
#[derive(Clone)]
pub(crate) struct K8sClient {
    pub(super) http: Client,
    pub(super) stream_http: Client,
    pub(super) api_url: Url,
    pub(super) namespace: String,
    pub(super) token_file: PathBuf,
    pub(super) tls_config: Option<Arc<ClientConfig>>,
}

impl K8sClient {
    fn resource_url(&self, resource: &str) -> String {
        format!(
            "{}api/v1/namespaces/{}/{resource}",
            self.api_url, self.namespace
        )
    }

    fn grouped_resource_url(&self, api_group_version: &str, resource: &str) -> String {
        format!(
            "{}apis/{api_group_version}/namespaces/{}/{resource}",
            self.api_url, self.namespace
        )
    }

    pub(super) async fn send_json(
        &self,
        method: Method,
        resource: &str,
        body: Option<&Value>,
    ) -> Result<Response, RuntimeError> {
        self.send_url_json(method, &self.resource_url(resource), body)
            .await
    }

    pub(super) async fn send_grouped_json(
        &self,
        method: Method,
        api_group_version: &str,
        resource: &str,
        body: Option<&Value>,
    ) -> Result<Response, RuntimeError> {
        self.send_url_json(
            method,
            &self.grouped_resource_url(api_group_version, resource),
            body,
        )
        .await
    }

    async fn send_url_json(
        &self,
        method: Method,
        url: &str,
        body: Option<&Value>,
    ) -> Result<Response, RuntimeError> {
        gatehouse_trace_context::operation_result(
            gatehouse_trace_context::Operation::KubernetesRequest,
            self.send_url_json_traced(method, url, body),
        )
        .await
    }

    async fn send_url_json_traced(
        &self,
        method: Method,
        url: &str,
        body: Option<&Value>,
    ) -> Result<Response, RuntimeError> {
        let token = self.read_bearer_token().await?;
        let mut req = self
            .http
            .request(method, url)
            .bearer_auth(token.expose_secret());
        if let Some(body) = body {
            req = req.json(body);
        }
        let response = req
            .send()
            .await
            .map_err(|_| RuntimeError::Backend("Kubernetes API request failed".into()))?;
        gatehouse_trace_context::note_status(response.status().as_u16());
        Ok(response)
    }

    pub(crate) async fn create_secret(
        &self,
        manifest: &Value,
    ) -> Result<SecretObject, RuntimeError> {
        let response = self
            .send_json(Method::POST, "secrets", Some(manifest))
            .await?;
        if response.status() != StatusCode::CREATED && response.status() != StatusCode::OK {
            return Err(RuntimeError::Backend(format!(
                "Kubernetes rejected secret creation (HTTP {})",
                response.status().as_u16()
            )));
        }
        let secret: SecretObject = response
            .json()
            .await
            .map_err(|_| RuntimeError::Backend("Kubernetes returned invalid secret JSON".into()))?;
        if secret.metadata.uid.is_empty() {
            return Err(RuntimeError::Backend(
                "Kubernetes secret response missing UID".into(),
            ));
        }
        Ok(secret)
    }

    pub(crate) async fn create_pod(&self, manifest: &Value) -> Result<PodObject, RuntimeError> {
        let response = self.send_json(Method::POST, "pods", Some(manifest)).await?;
        if response.status() != StatusCode::CREATED && response.status() != StatusCode::OK {
            return Err(RuntimeError::Backend(format!(
                "Kubernetes rejected pod creation (HTTP {})",
                response.status().as_u16()
            )));
        }
        let pod: PodObject = response
            .json()
            .await
            .map_err(|_| RuntimeError::Backend("Kubernetes returned invalid pod JSON".into()))?;
        if pod.metadata.uid.is_empty() {
            return Err(RuntimeError::Backend(
                "Kubernetes pod response missing UID".into(),
            ));
        }
        Ok(pod)
    }

    pub(crate) async fn get_pod(&self, name: &str) -> Result<Option<PodObject>, RuntimeError> {
        let response = self
            .send_json(Method::GET, &format!("pods/{name}"), None)
            .await?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !response.status().is_success() {
            return Err(RuntimeError::Backend(format!(
                "Kubernetes pod read failed (HTTP {})",
                response.status().as_u16()
            )));
        }
        let pod: PodObject = response
            .json()
            .await
            .map_err(|_| RuntimeError::Backend("Kubernetes returned invalid pod JSON".into()))?;
        Ok(Some(pod))
    }

    pub(crate) async fn get_secret(
        &self,
        name: &str,
    ) -> Result<Option<SecretObject>, RuntimeError> {
        let response = self
            .send_json(Method::GET, &format!("secrets/{name}"), None)
            .await?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !response.status().is_success() {
            return Err(RuntimeError::Backend(format!(
                "Kubernetes secret read failed (HTTP {})",
                response.status().as_u16()
            )));
        }
        let secret: SecretObject = response
            .json()
            .await
            .map_err(|_| RuntimeError::Backend("Kubernetes returned invalid secret JSON".into()))?;
        Ok(Some(secret))
    }

    /// Open a streaming HTTP GET to the container's `/log` subresource.
    pub(crate) async fn open_pod_log(
        &self,
        pod_name: &str,
    ) -> Result<Option<Response>, RuntimeError> {
        let token = self.read_bearer_token().await?;
        let url = format!(
            "{}api/v1/namespaces/{}/pods/{pod_name}/log?container={CONTAINER_NAME}&follow=true",
            self.api_url, self.namespace
        );
        let response = self
            .stream_http
            .get(url)
            .bearer_auth(token.expose_secret())
            .send()
            .await
            .map_err(|_| RuntimeError::Backend("Kubernetes pod log request failed".into()))?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !response.status().is_success() {
            return Err(RuntimeError::Backend(format!(
                "Kubernetes pod log stream rejected (HTTP {})",
                response.status().as_u16()
            )));
        }
        Ok(Some(response))
    }
}
