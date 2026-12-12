use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::Arc;

use orch_runtime::{ProcessExit, ProcessInspection, RuntimeError};
use rustls::ClientConfig;
use serde::Deserialize;

use crate::manifests::CONTAINER_NAME;

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct ObjectMeta {
    #[serde(default)]
    pub uid: String,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct PodObject {
    pub metadata: ObjectMeta,
    #[serde(default)]
    pub status: PodStatus,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct PodStatus {
    #[serde(default)]
    pub phase: String,
    #[serde(default, rename = "containerStatuses")]
    pub container_statuses: Vec<ContainerStatus>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct ContainerStatus {
    pub name: String,
    #[serde(default)]
    pub state: ContainerState,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct ContainerState {
    pub terminated: Option<ContainerTerminated>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct ContainerTerminated {
    #[serde(rename = "exitCode")]
    pub exit_code: i32,
    pub signal: Option<i32>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct SecretObject {
    pub metadata: ObjectMeta,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeleteResult {
    Deleted,
    AlreadyGone,
    PreconditionFailed,
}

pub(crate) fn inspect_pod_status(pod: &PodObject) -> Result<ProcessInspection, RuntimeError> {
    if let Some(terminated) = pod
        .status
        .container_statuses
        .iter()
        .find(|status| status.name == CONTAINER_NAME)
        .and_then(|status| status.state.terminated.as_ref())
    {
        return Ok(ProcessInspection::Exited(ProcessExit {
            code: Some(terminated.exit_code),
            signal: terminated.signal.filter(|&sig| sig != 0),
            is_success: terminated.exit_code == 0,
        }));
    }
    match pod.status.phase.as_str() {
        "" | "Pending" | "Running" | "Unknown" => Ok(ProcessInspection::Running),
        "Succeeded" => Ok(ProcessInspection::Exited(ProcessExit {
            code: Some(0),
            signal: None,
            is_success: true,
        })),
        "Failed" => Ok(ProcessInspection::Exited(ProcessExit {
            code: Some(1),
            signal: None,
            is_success: false,
        })),
        _ => Err(RuntimeError::Backend(
            "Kubernetes returned an unrecognized pod phase".into(),
        )),
    }
}

pub(crate) fn build_tls_config(ca_pem: &[u8]) -> Result<ClientConfig, RuntimeError> {
    let mut roots = rustls::RootCertStore::empty();
    let mut cursor = Cursor::new(ca_pem);
    let mut count = 0usize;
    for cert in rustls_pemfile::certs(&mut cursor) {
        let cert = cert
            .map_err(|_| RuntimeError::invalid("kubernetes.ca_file", "invalid PEM certificate"))?;
        roots
            .add(cert)
            .map_err(|_| RuntimeError::invalid("kubernetes.ca_file", "invalid CA certificate"))?;
        count += 1;
    }
    if count == 0 {
        return Err(RuntimeError::invalid(
            "kubernetes.ca_file",
            "contains no CA certificates",
        ));
    }
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| RuntimeError::Backend("failed to configure Kubernetes TLS client".into()))
        .map(|builder| builder.with_root_certificates(roots).with_no_client_auth())
}
