use std::path::{Path, PathBuf};
use std::time::Duration;

use bytes::Bytes;
use http::{Method, Request, StatusCode, header};
use http_body_util::{BodyExt, Full};
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use orch_runtime::RuntimeError;
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::net::UnixStream;
use tokio::time::timeout;

use super::payloads::{
    BootSource, DriveConfig, InstanceAction, InstanceActionType, InstanceInfo, MachineConfig,
    NetworkInterfaceConfig, VsockConfigPayload,
};

const MAX_RESPONSE_BYTES: usize = 1_048_576;
const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

/// HTTP/1.1 client for the Firecracker management API over a local Unix socket.
#[derive(Debug, Clone)]
pub struct FirecrackerApiClient {
    socket_path: PathBuf,
    request_timeout: Duration,
}

impl FirecrackerApiClient {
    pub fn new(socket_path: impl Into<PathBuf>) -> Self {
        Self {
            socket_path: socket_path.into(),
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
        }
    }

    #[must_use]
    pub fn with_timeout(mut self, request_timeout: Duration) -> Self {
        self.request_timeout = request_timeout;
        self
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    pub async fn instance_info(&self) -> Result<InstanceInfo, RuntimeError> {
        self.get_json("/").await
    }

    pub async fn put_machine_config(&self, config: &MachineConfig) -> Result<(), RuntimeError> {
        self.put_json("/machine-config", config).await
    }

    pub async fn put_boot_source(&self, source: &BootSource) -> Result<(), RuntimeError> {
        self.put_json("/boot-source", source).await
    }

    pub async fn put_drive(&self, drive: &DriveConfig) -> Result<(), RuntimeError> {
        ensure_identifier(&drive.drive_id, "drive_id")?;
        let path = format!("/drives/{}", drive.drive_id);
        self.put_json(&path, drive).await
    }

    pub async fn put_vsock(&self, vsock: &VsockConfigPayload) -> Result<(), RuntimeError> {
        self.put_json("/vsock", vsock).await
    }

    pub async fn put_network_interface(
        &self,
        nic: &NetworkInterfaceConfig,
    ) -> Result<(), RuntimeError> {
        ensure_identifier(&nic.iface_id, "iface_id")?;
        let path = format!("/network-interfaces/{}", nic.iface_id);
        self.put_json(&path, nic).await
    }

    pub async fn start_instance(&self) -> Result<(), RuntimeError> {
        self.put_json(
            "/actions",
            &InstanceAction {
                action_type: InstanceActionType::InstanceStart,
            },
        )
        .await
    }

    pub async fn send_ctrl_alt_del(&self) -> Result<(), RuntimeError> {
        self.put_json(
            "/actions",
            &InstanceAction {
                action_type: InstanceActionType::SendCtrlAltDel,
            },
        )
        .await
    }

    async fn get_json<T: DeserializeOwned>(&self, path: &str) -> Result<T, RuntimeError> {
        let bytes = self.send(Method::GET, path, None).await?;
        serde_json::from_slice(&bytes).map_err(|error| {
            RuntimeError::Backend(format!("Firecracker returned invalid JSON: {error}"))
        })
    }

    async fn put_json<T: Serialize>(&self, path: &str, payload: &T) -> Result<(), RuntimeError> {
        let body = serde_json::to_vec(payload).map_err(|error| {
            RuntimeError::Backend(format!("failed to encode Firecracker payload: {error}"))
        })?;
        let _ = self
            .send(Method::PUT, path, Some(Bytes::from(body)))
            .await?;
        Ok(())
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<Bytes>,
    ) -> Result<Vec<u8>, RuntimeError> {
        ensure_api_path(path)?;
        let future = self.send_inner(method, path, body);
        timeout(self.request_timeout, future)
            .await
            .map_err(|_| RuntimeError::Timeout("Firecracker API request"))?
    }

    async fn send_inner(
        &self,
        method: Method,
        path: &str,
        body: Option<Bytes>,
    ) -> Result<Vec<u8>, RuntimeError> {
        let stream = UnixStream::connect(&self.socket_path)
            .await
            .map_err(|error| RuntimeError::io("connect to Firecracker API socket", error))?;
        let (mut sender, connection) =
            http1::handshake(TokioIo::new(stream))
                .await
                .map_err(|error| {
                    RuntimeError::Backend(format!("Firecracker HTTP handshake failed: {error}"))
                })?;
        let conn_task = tokio::spawn(async move {
            let _ = connection.await;
        });

        let payload = body.unwrap_or_default();
        let mut builder = Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, "localhost")
            .header(header::ACCEPT, "application/json");
        if !payload.is_empty() {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
        }
        let request = builder.body(Full::new(payload)).map_err(|error| {
            RuntimeError::Backend(format!("invalid Firecracker request: {error}"))
        })?;

        let response = sender.send_request(request).await.map_err(|error| {
            RuntimeError::Backend(format!("Firecracker request failed: {error}"))
        })?;
        let status = response.status();
        let collected = read_bounded_body(response.into_body()).await;
        conn_task.abort();
        let bytes = collected?;

        if !status.is_success() {
            let reason = extract_fault_message(&bytes, status);
            return Err(RuntimeError::Backend(format!(
                "Firecracker API {path} rejected with HTTP {}: {reason}",
                status.as_u16()
            )));
        }
        Ok(bytes)
    }
}

async fn read_bounded_body(mut body: hyper::body::Incoming) -> Result<Vec<u8>, RuntimeError> {
    let mut output = Vec::new();
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|error| {
            RuntimeError::Backend(format!("failed reading Firecracker response: {error}"))
        })?;
        if let Some(chunk) = frame.data_ref() {
            if chunk.len() > MAX_RESPONSE_BYTES.saturating_sub(output.len()) {
                return Err(RuntimeError::OutputTooLarge);
            }
            output.extend_from_slice(chunk);
        }
    }
    Ok(output)
}

fn extract_fault_message(bytes: &[u8], status: StatusCode) -> String {
    if let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes)
        && let Some(fault) = value.get("fault_message").and_then(|item| item.as_str())
    {
        return fault.chars().take(256).collect();
    }
    status
        .canonical_reason()
        .unwrap_or("request failed")
        .to_owned()
}

fn ensure_api_path(path: &str) -> Result<(), RuntimeError> {
    let valid = path.starts_with('/')
        && !path.starts_with("//")
        && !path.contains(['?', '#', '\\', '\0'])
        && !path.split('/').any(|part| part == "." || part == "..")
        && path
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"/-_".contains(&byte));
    if !valid {
        return Err(RuntimeError::invalid(
            "firecracker.api_path",
            "contains invalid API path characters",
        ));
    }
    Ok(())
}

fn ensure_identifier(value: &str, field: &'static str) -> Result<(), RuntimeError> {
    let valid = !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte));
    if !valid {
        return Err(RuntimeError::invalid(field, "must be an ASCII identifier"));
    }
    Ok(())
}
