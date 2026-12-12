use std::sync::Arc;

use orch_runtime::RuntimeError;
use rustls::ClientConfig;
use url::{Url, form_urlencoded};

use super::handshake::{AttachAttempt, connect_subresource};
use crate::manifests::CONTAINER_NAME;

/// Connect to the Kubernetes `pods/exec` WebSocket subresource in interactive TTY mode.
pub(crate) async fn connect_exec_pty(
    api_url: &Url,
    tls_config: Option<Arc<ClientConfig>>,
    namespace: &str,
    pod_name: &str,
    command: &[String],
    bearer_token: &str,
) -> Result<AttachAttempt, RuntimeError> {
    let path = {
        let mut query = form_urlencoded::Serializer::new(String::new());
        query.append_pair("container", CONTAINER_NAME);
        query.append_pair("stdin", "true");
        query.append_pair("stdout", "true");
        query.append_pair("stderr", "false");
        query.append_pair("tty", "true");
        for arg in command {
            query.append_pair("command", arg);
        }
        format!(
            "/api/v1/namespaces/{namespace}/pods/{pod_name}/exec?{}",
            query.finish()
        )
    };
    connect_subresource(
        api_url,
        tls_config,
        &path,
        "v5.channel.k8s.io, v4.channel.k8s.io",
        bearer_token,
    )
    .await
}

/// Connect to the Kubernetes `pods/portforward` WebSocket subresource (`v4.channel.k8s.io`).
pub(crate) async fn connect_portforward(
    api_url: &Url,
    tls_config: Option<Arc<ClientConfig>>,
    namespace: &str,
    pod_name: &str,
    container_port: u16,
    bearer_token: &str,
) -> Result<AttachAttempt, RuntimeError> {
    let path = format!(
        "/api/v1/namespaces/{namespace}/pods/{pod_name}/portforward?ports={container_port}"
    );
    connect_subresource(
        api_url,
        tls_config,
        &path,
        "v4.channel.k8s.io",
        bearer_token,
    )
    .await
}
