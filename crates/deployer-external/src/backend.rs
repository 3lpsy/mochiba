use crate::{
    ExternalDeployConfig,
    client::BridgeClient,
    wire::{BootstrapPayload, ListWorkersResponse, ProvisionRequest, parse_canonical_lease_id},
};
use async_trait::async_trait;
use deployer::{Backend, Bootstrap, DeployError};
use reqwest::{
    Method, StatusCode,
    header::{HeaderName, HeaderValue},
};
use std::{collections::BTreeSet, time::Duration};
use url::Url;
use uuid::Uuid;

pub(crate) const MAX_LIST_PAGES: usize = 100;
pub(crate) const MAX_LIST_ITEMS: usize = 10_000;
const MAX_CURSOR_BYTES: usize = 1_024;
const MAX_BOOTSTRAP_ENDPOINT_BYTES: usize = 2_048;
const IDEMPOTENCY_KEY_HEADER: HeaderName = HeaderName::from_static("idempotency-key");

#[async_trait]
impl Backend for ExternalDeployConfig {
    async fn provision(&self, id: Uuid, bootstrap: &Bootstrap) -> Result<(), DeployError> {
        self.ensure_valid_for_request()?;
        if id.is_nil() {
            return Err(DeployError::Invalid);
        }
        bootstrap.ensure_zero_secret()?;
        ensure_valid_bootstrap_endpoint(&bootstrap.endpoint)?;

        let client = BridgeClient::connect(self).await?;
        let lease_header =
            HeaderValue::from_str(&id.to_string()).map_err(|_| DeployError::Invalid)?;
        let payload = ProvisionRequest {
            lease_id: id,
            machine_name: Bootstrap::machine_name(id),
            bootstrap: BootstrapPayload {
                endpoint: &bootstrap.endpoint,
                server_ca: &bootstrap.server_ca,
                token: &bootstrap.token,
                orchestrator_config: &bootstrap.orchestrator_config,
            },
            provider_config: self.provider_config.as_ref(),
        };

        let response = client
            .send_json(
                Method::POST,
                &["v1", "workers"],
                Some((IDEMPOTENCY_KEY_HEADER, lease_header)),
                &payload,
            )
            .await?;

        match response.status() {
            StatusCode::OK | StatusCode::CREATED | StatusCode::ACCEPTED => Ok(()),
            StatusCode::CONFLICT => {
                tracing::warn!(
                    lease_id = %id,
                    status = StatusCode::CONFLICT.as_u16(),
                    "external provisioner reported worker conflict"
                );
                Err(DeployError::Conflict)
            }
            status => {
                tracing::warn!(
                    lease_id = %id,
                    status = status.as_u16(),
                    "external provisioner rejected provision request"
                );
                Err(DeployError::Unavailable)
            }
        }
    }

    async fn destroy(&self, id: Uuid) -> Result<(), DeployError> {
        self.ensure_valid_for_request()?;
        if id.is_nil() {
            return Err(DeployError::Invalid);
        }
        let client = BridgeClient::connect(self).await?;
        let id_segment = id.to_string();
        let response = client
            .send_empty(Method::DELETE, &["v1", "workers", &id_segment], None)
            .await?;

        match response.status() {
            StatusCode::OK | StatusCode::NO_CONTENT | StatusCode::NOT_FOUND => Ok(()),
            StatusCode::ACCEPTED => {
                // Retain the worker slot until the external provisioner confirms teardown completed.
                tracing::info!(
                    lease_id = %id,
                    status = StatusCode::ACCEPTED.as_u16(),
                    "external provisioner accepted async destroy; retaining slot until confirmed gone"
                );
                Err(DeployError::Unavailable)
            }
            StatusCode::CONFLICT => {
                tracing::warn!(
                    lease_id = %id,
                    status = StatusCode::CONFLICT.as_u16(),
                    "external provisioner reported destroy conflict"
                );
                Err(DeployError::Conflict)
            }
            status => {
                tracing::warn!(
                    lease_id = %id,
                    status = status.as_u16(),
                    "external provisioner failed destroy request"
                );
                Err(DeployError::Unavailable)
            }
        }
    }

    async fn list_managed(&self) -> Result<Vec<Uuid>, DeployError> {
        self.list_managed_with_deadline(Duration::from_secs(self.timeout_secs))
            .await
    }
}

impl ExternalDeployConfig {
    pub(crate) async fn list_managed_with_deadline(
        &self,
        deadline: Duration,
    ) -> Result<Vec<Uuid>, DeployError> {
        self.ensure_valid_for_request()?;
        if let Ok(result) = tokio::time::timeout(deadline, self.list_managed_pages()).await {
            result
        } else {
            tracing::warn!(
                deadline_secs = deadline.as_secs(),
                "external provisioner list_managed exceeded aggregate deadline"
            );
            Err(DeployError::Unavailable)
        }
    }

    async fn list_managed_pages(&self) -> Result<Vec<Uuid>, DeployError> {
        let client = BridgeClient::connect(self).await?;
        let mut ids = BTreeSet::new();
        let mut seen_cursors = BTreeSet::new();
        let mut cursor: Option<String> = None;
        let mut seen_items: usize = 0;

        for page_num in 1..=MAX_LIST_PAGES {
            let query = cursor.as_deref().map(|value| ("cursor", value));
            let response = client
                .send_empty(Method::GET, &["v1", "workers"], query)
                .await?;
            if response.status() != StatusCode::OK {
                tracing::warn!(
                    page = page_num,
                    status = response.status().as_u16(),
                    "external provisioner failed list_managed request"
                );
                return Err(DeployError::Unavailable);
            }
            let page: ListWorkersResponse = BridgeClient::read_bounded_json(response).await?;
            seen_items = seen_items.saturating_add(page.items.len());
            if seen_items > MAX_LIST_ITEMS {
                tracing::warn!(
                    page = page_num,
                    max_items = MAX_LIST_ITEMS,
                    "external provisioner exceeded managed worker item limit"
                );
                return Err(DeployError::Unavailable);
            }
            for item in page.items {
                let id = parse_canonical_lease_id(&item.lease_id)?;
                ids.insert(id);
            }
            match page.next {
                None => return Ok(ids.into_iter().collect()),
                Some(next) => {
                    if !is_valid_cursor(&next) || !seen_cursors.insert(next.clone()) {
                        tracing::warn!(
                            page = page_num,
                            "external provisioner returned invalid or duplicate pagination cursor"
                        );
                        return Err(DeployError::Unavailable);
                    }
                    if page_num == MAX_LIST_PAGES {
                        tracing::warn!(
                            page = page_num,
                            "external provisioner exceeded pagination page limit"
                        );
                        return Err(DeployError::Unavailable);
                    }
                    cursor = Some(next);
                }
            }
        }
        Err(DeployError::Unavailable)
    }
}

fn ensure_valid_bootstrap_endpoint(endpoint: &str) -> Result<(), DeployError> {
    if endpoint.is_empty()
        || endpoint.len() > MAX_BOOTSTRAP_ENDPOINT_BYTES
        || endpoint.bytes().any(|b| b <= 0x20 || b == 0x7f)
    {
        return Err(DeployError::Invalid);
    }
    let parsed = Url::parse(endpoint).map_err(|_| DeployError::Invalid)?;
    if parsed.scheme() != "https"
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(DeployError::Invalid);
    }
    Ok(())
}

fn is_valid_cursor(cursor: &str) -> bool {
    !cursor.is_empty()
        && cursor.len() <= MAX_CURSOR_BYTES
        && !cursor
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}'))
}
