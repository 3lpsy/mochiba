use std::path::{Path, PathBuf};
use std::time::Duration;

use bytes::Bytes;
use deployer::DeployError;
use http::{Method, Request, header};
use http_body_util::{BodyExt, Full};
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use serde::Serialize;
use tokio::net::UnixStream;
use tokio::time::timeout;

use super::payloads::{
    ActionPayload, BootSourcePayload, DrivePayload, MachineConfigPayload, NetworkInterfacePayload,
    ensure_api_path, ensure_identifier,
};

const MAX_RESPONSE_BYTES: usize = 1_048_576;
const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

/// Bounded HTTP/1.1-over-Unix-socket client for the Firecracker management API.
#[derive(Debug, Clone)]
pub(crate) struct FirecrackerApiClient {
    socket_path: PathBuf,
    request_timeout: Duration,
}

impl FirecrackerApiClient {
    pub(crate) fn new(socket_path: impl Into<PathBuf>) -> Self {
        Self {
            socket_path: socket_path.into(),
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
        }
    }

    pub(crate) fn with_timeout(mut self, request_timeout: Duration) -> Self {
        self.request_timeout = request_timeout;
        self
    }

    pub(crate) async fn put_machine_config(
        &self,
        vcpu_count: u8,
        mem_size_mib: u32,
    ) -> Result<(), DeployError> {
        self.put_json(
            "/machine-config",
            &MachineConfigPayload {
                vcpu_count,
                mem_size_mib,
                smt: false,
                track_dirty_pages: false,
            },
        )
        .await
    }

    pub(crate) async fn put_boot_source(
        &self,
        kernel_image_path: &str,
        boot_args: &str,
    ) -> Result<(), DeployError> {
        self.put_json(
            "/boot-source",
            &BootSourcePayload {
                kernel_image_path,
                boot_args,
            },
        )
        .await
    }

    pub(crate) async fn put_drive(
        &self,
        drive_id: &str,
        path_on_host: &str,
        is_root_device: bool,
        is_read_only: bool,
    ) -> Result<(), DeployError> {
        ensure_identifier(drive_id)?;
        let path = format!("/drives/{drive_id}");
        self.put_json(
            &path,
            &DrivePayload {
                drive_id,
                path_on_host,
                is_root_device,
                is_read_only,
            },
        )
        .await
    }

    pub(crate) async fn put_network_interface(
        &self,
        iface_id: &str,
        host_dev_name: &str,
        guest_mac: &str,
    ) -> Result<(), DeployError> {
        ensure_identifier(iface_id)?;
        let path = format!("/network-interfaces/{iface_id}");
        self.put_json(
            &path,
            &NetworkInterfacePayload {
                iface_id,
                host_dev_name,
                guest_mac,
            },
        )
        .await
    }

    pub(crate) async fn start_instance(&self) -> Result<(), DeployError> {
        self.put_json(
            "/actions",
            &ActionPayload {
                action_type: "InstanceStart",
            },
        )
        .await
    }

    pub(crate) async fn send_ctrl_alt_del(&self) -> Result<(), DeployError> {
        self.put_json(
            "/actions",
            &ActionPayload {
                action_type: "SendCtrlAltDel",
            },
        )
        .await
    }

    async fn put_json<T: Serialize>(&self, path: &str, payload: &T) -> Result<(), DeployError> {
        ensure_api_path(path)?;
        let body = serde_json::to_vec(payload).map_err(|_| DeployError::Unavailable)?;
        timeout(
            self.request_timeout,
            self.send_inner(Method::PUT, path, Bytes::from(body)),
        )
        .await
        .map_err(|_| DeployError::Unavailable)?
    }

    async fn send_inner(&self, method: Method, path: &str, body: Bytes) -> Result<(), DeployError> {
        let stream = UnixStream::connect(&self.socket_path)
            .await
            .map_err(|_| DeployError::Unavailable)?;
        let (mut sender, connection) = http1::handshake(TokioIo::new(stream))
            .await
            .map_err(|_| DeployError::Unavailable)?;
        let conn_task = tokio::spawn(async move {
            let _ = connection.await;
        });

        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, "localhost")
            .header(header::ACCEPT, "application/json")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Full::new(body))
            .map_err(|_| DeployError::Unavailable)?;

        let response = sender
            .send_request(request)
            .await
            .map_err(|_| DeployError::Unavailable)?;
        let status = response.status();
        let read_result = read_bounded_body(response.into_body()).await;
        conn_task.abort();
        let _ = read_result?;

        if status.is_success() {
            Ok(())
        } else {
            Err(DeployError::Unavailable)
        }
    }
}

/// Wait until the Firecracker API socket exists and accepts connections, or `child` exits early.
pub(crate) async fn wait_for_socket(
    socket_path: &Path,
    child: &mut tokio::process::Child,
    limit: Duration,
) -> Result<(), DeployError> {
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        if let Ok(Some(_)) = child.try_wait() {
            return Err(DeployError::Unavailable);
        }
        if UnixStream::connect(socket_path).await.is_ok() {
            return Ok(());
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return Err(DeployError::Unavailable);
        }
        tokio::time::sleep((deadline - now).min(Duration::from_millis(25))).await;
    }
}

async fn read_bounded_body(mut body: hyper::body::Incoming) -> Result<Vec<u8>, DeployError> {
    let mut output = Vec::new();
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|_| DeployError::Unavailable)?;
        if let Some(chunk) = frame.data_ref() {
            if chunk.len() > MAX_RESPONSE_BYTES.saturating_sub(output.len()) {
                return Err(DeployError::Unavailable);
            }
            output.extend_from_slice(chunk);
        }
    }
    Ok(output)
}
