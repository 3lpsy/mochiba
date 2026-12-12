use crate::{KubernetesConfig, manifests};
use deployer::{Bootstrap, DeployError};
use reqwest::{Client, Method, RequestBuilder, Response, StatusCode};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};
use uuid::Uuid;

pub(super) const LIST_PAGE_LIMIT: &str = "200";
const MAX_PAGES: usize = 50;
const MAX_PAGE_BYTES: usize = 2_097_152;

#[derive(Deserialize)]
struct Object {
    metadata: Metadata,
}

#[derive(Deserialize)]
struct Metadata {
    #[serde(default)]
    name: String,
    #[serde(default)]
    uid: String,
    #[serde(default)]
    labels: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct ObjectList {
    #[serde(default)]
    metadata: ListMetadata,
    #[serde(default)]
    items: Vec<Object>,
}

#[derive(Default, Deserialize)]
struct ListMetadata {
    #[serde(default, rename = "continue")]
    continue_token: Option<String>,
}

pub(super) struct Namespace {
    pub(super) client: Client,
    pub(super) base: String,
    pub(super) token: String,
}

impl Namespace {
    pub(super) async fn connect(config: &KubernetesConfig) -> Result<Self, DeployError> {
        config.validate()?;
        let ca = tokio::fs::read(&config.ca_file)
            .await
            .map_err(|_| DeployError::Unavailable)?;
        let cert = reqwest::Certificate::from_pem(&ca).map_err(|_| DeployError::Invalid)?;
        let client = Client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(30))
            .add_root_certificate(cert)
            .build()
            .map_err(|_| DeployError::Invalid)?;
        let token = tokio::fs::read_to_string(&config.token_file)
            .await
            .map_err(|_| DeployError::Unavailable)?;
        Ok(Self {
            client,
            base: format!("{}api/v1/namespaces/{}", config.api, config.namespace),
            token,
        })
    }

    fn request(&self, method: Method, resource: &str) -> RequestBuilder {
        self.client
            .request(method, format!("{}/{resource}", self.base))
            .bearer_auth(self.token.trim())
    }

    pub(super) async fn provision(
        &self,
        config: &KubernetesConfig,
        id: Uuid,
        bootstrap: &Bootstrap,
    ) -> Result<(), DeployError> {
        self.create("secrets", manifests::secret(id, bootstrap))
            .await?;
        if let Err(err) = self
            .create("pods", manifests::pod(config, id, bootstrap))
            .await
        {
            // Best-effort cleanup so a failed pod launch does not leak the bootstrap Secret.
            let _ = self.remove("secrets", id).await;
            return Err(err);
        }
        Ok(())
    }

    async fn create(&self, kind: &str, body: Value) -> Result<(), DeployError> {
        let status = self
            .request(Method::POST, kind)
            .json(&body)
            .send()
            .await
            .map_err(|_| DeployError::Unavailable)?
            .status();
        if status == StatusCode::CONFLICT {
            return Err(DeployError::Conflict);
        }
        if status == StatusCode::CREATED {
            Ok(())
        } else {
            Err(DeployError::Unavailable)
        }
    }

    pub(super) async fn remove(&self, kind: &str, id: Uuid) -> Result<(), DeployError> {
        let path = format!("{kind}/{}", Bootstrap::machine_name(id));
        let get = self
            .request(Method::GET, &path)
            .send()
            .await
            .map_err(|_| DeployError::Unavailable)?;
        if get.status() == StatusCode::NOT_FOUND {
            return Ok(());
        }
        let row: Object = decode_bounded(get).await?;
        if row.metadata.labels.get(manifests::LEASE) != Some(&id.to_string())
            || row
                .metadata
                .labels
                .get(manifests::MANAGED_BY)
                .map(String::as_str)
                != Some(manifests::MANAGED_BY_VALUE)
            || row.metadata.uid.is_empty()
        {
            return Err(DeployError::Conflict);
        }
        let status = self
            .request(Method::DELETE, &path)
            .json(&json!({
                "apiVersion": "v1",
                "kind": "DeleteOptions",
                "preconditions": {"uid": row.metadata.uid}
            }))
            .send()
            .await
            .map_err(|_| DeployError::Unavailable)?
            .status();
        // A 2xx can still leave a terminating pod. Keep the lease charged until GET sees 404.
        if status == StatusCode::NOT_FOUND {
            Ok(())
        } else {
            Err(DeployError::Unavailable)
        }
    }

    pub(super) async fn destroy(&self, id: Uuid) -> Result<(), DeployError> {
        // Attempt both deletions so a terminating pod never blocks deleting its bootstrap Secret.
        let pod = self.remove("pods", id).await;
        let secret = self.remove("secrets", id).await;
        match (pod, secret) {
            (Ok(()), Ok(())) => Ok(()),
            (Err(DeployError::Conflict), _) | (_, Err(DeployError::Conflict)) => {
                Err(DeployError::Conflict)
            }
            (Err(err), _) | (_, Err(err)) => Err(err),
        }
    }

    pub(super) async fn list_managed(&self) -> Result<Vec<Uuid>, DeployError> {
        let mut ids = BTreeSet::new();
        for kind in ["pods", "secrets"] {
            self.list_kind(kind, &mut ids).await?;
        }
        Ok(ids.into_iter().collect())
    }

    async fn list_kind(&self, kind: &str, ids: &mut BTreeSet<Uuid>) -> Result<(), DeployError> {
        let selector = format!(
            "{}={},{}",
            manifests::MANAGED_BY,
            manifests::MANAGED_BY_VALUE,
            manifests::LEASE
        );
        let mut continue_token: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let mut query = vec![
                ("labelSelector", selector.as_str()),
                ("limit", LIST_PAGE_LIMIT),
            ];
            if let Some(token) = continue_token.as_deref() {
                query.push(("continue", token));
            }
            let response = self
                .request(Method::GET, kind)
                .query(&query)
                .send()
                .await
                .map_err(|_| DeployError::Unavailable)?;
            let page: ObjectList = decode_bounded(response).await?;
            for item in page.items {
                if let Some(id) = Bootstrap::parse_machine_name(&item.metadata.name)
                    && item
                        .metadata
                        .labels
                        .get(manifests::LEASE)
                        .is_some_and(|label| label == &id.to_string())
                    && item
                        .metadata
                        .labels
                        .get(manifests::MANAGED_BY)
                        .map(String::as_str)
                        == Some(manifests::MANAGED_BY_VALUE)
                {
                    ids.insert(id);
                }
            }
            match page.metadata.continue_token {
                Some(token) if !token.is_empty() => continue_token = Some(token),
                _ => break,
            }
        }
        Ok(())
    }
}

async fn decode_bounded<T: DeserializeOwned>(response: Response) -> Result<T, DeployError> {
    let mut response = response
        .error_for_status()
        .map_err(|_| DeployError::Unavailable)?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| DeployError::Unavailable)?
    {
        if bytes.len() + chunk.len() > MAX_PAGE_BYTES {
            return Err(DeployError::Unavailable);
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| DeployError::Unavailable)
}
