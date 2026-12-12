use std::time::Duration;

use orch_runtime::RuntimeError;
use reqwest::{Method, StatusCode};
use serde_json::json;

use super::http::K8sClient;
use super::types::DeleteResult;
use crate::manifests::{is_owned_pod, is_owned_secret};

impl K8sClient {
    pub(crate) async fn delete_with_uid(
        &self,
        kind: &str,
        name: &str,
        uid: &str,
        grace_period_seconds: Option<u64>,
    ) -> Result<DeleteResult, RuntimeError> {
        let mut options = json!({
            "apiVersion": "v1",
            "kind": "DeleteOptions",
            "preconditions": { "uid": uid },
        });
        if let Some(grace) = grace_period_seconds {
            options["gracePeriodSeconds"] = json!(grace);
        }
        let response = self
            .send_json(Method::DELETE, &format!("{kind}/{name}"), Some(&options))
            .await?;
        match response.status() {
            StatusCode::NOT_FOUND => Ok(DeleteResult::AlreadyGone),
            StatusCode::CONFLICT => Ok(DeleteResult::PreconditionFailed),
            status if status.is_success() => Ok(DeleteResult::Deleted),
            status => Err(RuntimeError::Backend(format!(
                "Kubernetes rejected {kind} delete (HTTP {})",
                status.as_u16()
            ))),
        }
    }

    /// Delete a verified Gatehouse pod with UID precondition and poll until kubelet confirms removal.
    pub(crate) async fn delete_pod_verified(
        &self,
        pod_name: &str,
        expected_uid: Option<&str>,
        timeout: Duration,
        poll_interval: Duration,
    ) -> Result<(), RuntimeError> {
        let Some(pod) = self.get_pod(pod_name).await? else {
            return Ok(());
        };
        if !is_owned_pod(&pod.metadata.labels) || pod.metadata.uid.is_empty() {
            return Err(RuntimeError::Backend(
                "refused to delete pod without Gatehouse ownership labels".into(),
            ));
        }
        if let Some(uid) = expected_uid
            && pod.metadata.uid != uid
        {
            return Err(RuntimeError::Backend(
                "refused to delete pod whose UID does not match session identity".into(),
            ));
        }
        let uid = pod.metadata.uid;
        // Avoid gracePeriodSeconds=0 (force-delete) so etcd retains the pod until kubelet terminates it.
        match self
            .delete_with_uid("pods", pod_name, &uid, Some(1))
            .await?
        {
            DeleteResult::AlreadyGone => return Ok(()),
            DeleteResult::PreconditionFailed => {
                return Err(RuntimeError::Backend(
                    "pod UID changed before deletion precondition succeeded".into(),
                ));
            }
            DeleteResult::Deleted => {}
        }
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            match self.get_pod(pod_name).await? {
                None => return Ok(()),
                Some(current) if current.metadata.uid != uid => return Ok(()),
                Some(_) => {}
            }
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return Err(RuntimeError::Timeout("wait for Kubernetes pod removal"));
            }
            tokio::time::sleep((deadline - now).min(poll_interval)).await;
        }
    }

    /// Delete a verified Gatehouse session secret with UID precondition and poll until removed.
    pub(crate) async fn delete_secret_verified(
        &self,
        secret_name: &str,
        pod_name: &str,
        expected_uid: Option<&str>,
        timeout: Duration,
        poll_interval: Duration,
    ) -> Result<(), RuntimeError> {
        let Some(secret) = self.get_secret(secret_name).await? else {
            return Ok(());
        };
        if !is_owned_secret(&secret.metadata.labels, pod_name) || secret.metadata.uid.is_empty() {
            return Err(RuntimeError::Backend(
                "refused to delete secret without Gatehouse ownership labels".into(),
            ));
        }
        if let Some(uid) = expected_uid
            && secret.metadata.uid != uid
        {
            return Err(RuntimeError::Backend(
                "refused to delete secret whose UID does not match session identity".into(),
            ));
        }
        let uid = secret.metadata.uid;
        match self
            .delete_with_uid("secrets", secret_name, &uid, None)
            .await?
        {
            DeleteResult::AlreadyGone => return Ok(()),
            DeleteResult::PreconditionFailed => {
                return Err(RuntimeError::Backend(
                    "secret UID changed before deletion precondition succeeded".into(),
                ));
            }
            DeleteResult::Deleted => {}
        }
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            match self.get_secret(secret_name).await? {
                None => return Ok(()),
                Some(current) if current.metadata.uid != uid => return Ok(()),
                Some(_) => {}
            }
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return Err(RuntimeError::Timeout("wait for Kubernetes secret removal"));
            }
            tokio::time::sleep((deadline - now).min(poll_interval)).await;
        }
    }
}
