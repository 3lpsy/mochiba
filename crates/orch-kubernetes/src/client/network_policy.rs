use std::time::Duration;

use orch_runtime::RuntimeError;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use super::http::K8sClient;
use super::types::{DeleteResult, SecretObject};
use crate::manifests::is_owned_secret;

const NETWORKING_GROUP: &str = "networking.k8s.io/v1";

impl K8sClient {
    pub(crate) async fn probe_network_policy_list(&self) -> Result<(), RuntimeError> {
        let response = self
            .send_grouped_json(
                Method::GET,
                NETWORKING_GROUP,
                "networkpolicies?limit=1",
                None,
            )
            .await?;
        if !response.status().is_success() {
            return Err(RuntimeError::Backend(format!(
                "Kubernetes NetworkPolicy list probe failed (HTTP {})",
                response.status().as_u16()
            )));
        }
        Ok(())
    }

    pub(crate) async fn probe_network_policy_dry_run_create(
        &self,
        manifest: &Value,
    ) -> Result<(), RuntimeError> {
        let response = self
            .send_grouped_json(
                Method::POST,
                NETWORKING_GROUP,
                "networkpolicies?dryRun=All",
                Some(manifest),
            )
            .await?;
        if response.status() != StatusCode::CREATED && response.status() != StatusCode::OK {
            return Err(RuntimeError::Backend(format!(
                "Kubernetes NetworkPolicy dry-run create failed (HTTP {})",
                response.status().as_u16()
            )));
        }
        Ok(())
    }

    pub(crate) async fn create_network_policy(
        &self,
        manifest: &Value,
    ) -> Result<SecretObject, RuntimeError> {
        let response = self
            .send_grouped_json(
                Method::POST,
                NETWORKING_GROUP,
                "networkpolicies",
                Some(manifest),
            )
            .await?;
        if response.status() != StatusCode::CREATED && response.status() != StatusCode::OK {
            return Err(RuntimeError::Backend(format!(
                "Kubernetes rejected NetworkPolicy creation (HTTP {})",
                response.status().as_u16()
            )));
        }
        let policy: SecretObject = response.json().await.map_err(|_| {
            RuntimeError::Backend("Kubernetes returned invalid NetworkPolicy JSON".into())
        })?;
        if policy.metadata.uid.is_empty() {
            return Err(RuntimeError::Backend(
                "Kubernetes NetworkPolicy response missing UID".into(),
            ));
        }
        Ok(policy)
    }

    pub(crate) async fn get_network_policy(
        &self,
        name: &str,
    ) -> Result<Option<SecretObject>, RuntimeError> {
        let response = self
            .send_grouped_json(
                Method::GET,
                NETWORKING_GROUP,
                &format!("networkpolicies/{name}"),
                None,
            )
            .await?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !response.status().is_success() {
            return Err(RuntimeError::Backend(format!(
                "Kubernetes NetworkPolicy read failed (HTTP {})",
                response.status().as_u16()
            )));
        }
        let policy: SecretObject = response.json().await.map_err(|_| {
            RuntimeError::Backend("Kubernetes returned invalid NetworkPolicy JSON".into())
        })?;
        Ok(Some(policy))
    }

    /// Delete a verified Gatehouse `NetworkPolicy` with UID precondition and poll until removed.
    pub(crate) async fn delete_network_policy_verified(
        &self,
        policy_name: &str,
        pod_name: &str,
        expected_uid: Option<&str>,
        timeout: Duration,
        poll_interval: Duration,
    ) -> Result<(), RuntimeError> {
        let Some(policy) = self.get_network_policy(policy_name).await? else {
            return Ok(());
        };
        if !is_owned_secret(&policy.metadata.labels, pod_name) || policy.metadata.uid.is_empty() {
            return Err(RuntimeError::Backend(
                "refused to delete NetworkPolicy without Gatehouse ownership labels".into(),
            ));
        }
        if let Some(uid) = expected_uid
            && policy.metadata.uid != uid
        {
            return Err(RuntimeError::Backend(
                "refused to delete NetworkPolicy whose UID does not match session identity".into(),
            ));
        }
        let uid = policy.metadata.uid;
        let options = json!({
            "apiVersion": "v1",
            "kind": "DeleteOptions",
            "preconditions": { "uid": uid },
        });
        let response = self
            .send_grouped_json(
                Method::DELETE,
                NETWORKING_GROUP,
                &format!("networkpolicies/{policy_name}"),
                Some(&options),
            )
            .await?;
        let delete_result = match response.status() {
            StatusCode::NOT_FOUND => DeleteResult::AlreadyGone,
            StatusCode::CONFLICT => DeleteResult::PreconditionFailed,
            status if status.is_success() => DeleteResult::Deleted,
            status => {
                return Err(RuntimeError::Backend(format!(
                    "Kubernetes rejected NetworkPolicy delete (HTTP {})",
                    status.as_u16()
                )));
            }
        };
        match delete_result {
            DeleteResult::AlreadyGone => return Ok(()),
            DeleteResult::PreconditionFailed => {
                return Err(RuntimeError::Backend(
                    "NetworkPolicy UID changed before deletion precondition succeeded".into(),
                ));
            }
            DeleteResult::Deleted => {}
        }
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            match self.get_network_policy(policy_name).await? {
                None => return Ok(()),
                Some(current) if current.metadata.uid != uid => return Ok(()),
                Some(_) => {}
            }
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return Err(RuntimeError::Timeout(
                    "wait for Kubernetes NetworkPolicy removal",
                ));
            }
            tokio::time::sleep((deadline - now).min(poll_interval)).await;
        }
    }
}
