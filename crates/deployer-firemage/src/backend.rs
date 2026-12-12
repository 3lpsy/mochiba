use crate::{FiremageConfig, client::Api, vm};
use async_trait::async_trait;
use deployer::{Backend, Bootstrap, DeployError};
use reqwest::Method;
use serde::Deserialize;
use serde_json::json;
use std::collections::BTreeSet;
use uuid::Uuid;

const LIST_PAGE_SIZE: usize = 100;
const MAX_LIST_PAGES: usize = 50;

#[derive(Deserialize)]
struct Vm {
    id: Uuid,
    owner_id: Uuid,
    spec: Identity,
    state: State,
}

#[derive(Deserialize)]
struct Identity {
    name: String,
    #[serde(default)]
    environment: serde_json::Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum State {
    Defined,
    Ready,
    Starting,
    Running,
    Paused,
    Stopping,
    Stopped,
    Failed,
    Unknown,
}

#[derive(Deserialize)]
struct Page {
    items: Vec<Vm>,
    total: usize,
}

#[async_trait]
impl Backend for FiremageConfig {
    async fn provision(&self, id: Uuid, bootstrap: &Bootstrap) -> Result<(), DeployError> {
        Api::connect(self)
            .await?
            .provision(self, id, bootstrap)
            .await
    }

    async fn destroy(&self, id: Uuid) -> Result<(), DeployError> {
        Api::connect(self).await?.destroy(self, id).await
    }

    async fn list_managed(&self) -> Result<Vec<Uuid>, DeployError> {
        Api::connect(self).await?.list_managed(self).await
    }
}

impl Api {
    async fn find(&self, cfg: &FiremageConfig, id: Uuid) -> Result<Option<Vm>, DeployError> {
        let name = Bootstrap::machine_name(id);
        let page: Page = self
            .get(&format!("v1/vms/page?search={name}&per_page=10"))
            .await?;
        if page.total > page.items.len() {
            return Err(DeployError::Conflict);
        }
        let mut matches = page
            .items
            .into_iter()
            .filter(|vm| vm.owner_id == cfg.owner_id && vm.spec.name == name);
        let existing = matches.next();
        if matches.next().is_some() {
            return Err(DeployError::Conflict);
        }
        if let Some(vm) = &existing {
            vm.ensure_owned(cfg, id)?;
        }
        Ok(existing)
    }

    async fn cleanup_secrets(&self, name: &str) {
        for suffix in ["token", "config"] {
            let _ = self.delete(&format!("v1/secrets/{name}-{suffix}")).await;
        }
    }

    pub(crate) async fn provision(
        &self,
        cfg: &FiremageConfig,
        id: Uuid,
        bootstrap: &Bootstrap,
    ) -> Result<(), DeployError> {
        bootstrap.ensure_zero_secret()?;
        let route = self.guest_route(cfg, &bootstrap.endpoint).await?;
        let name = Bootstrap::machine_name(id);
        let vm = if let Some(existing) = self.find(cfg, id).await? {
            existing
        } else {
            for (suffix, value) in [
                ("token", &bootstrap.token),
                ("config", &bootstrap.orchestrator_config),
            ] {
                let put = self
                    .send(
                        Method::PUT,
                        &format!("v1/secrets/{name}-{suffix}"),
                        Some(&json!({"value": value})),
                    )
                    .await
                    .and_then(Self::success);
                if let Err(err) = put {
                    self.cleanup_secrets(&name).await;
                    return Err(err);
                }
            }
            let body = match vm::definition(cfg, id, &route, bootstrap) {
                Ok(body) => body,
                Err(err) => {
                    self.cleanup_secrets(&name).await;
                    return Err(err);
                }
            };
            let created = match self.send(Method::POST, "v1/vms", Some(&body)).await {
                Ok(response) => Self::decode(response).await,
                Err(err) => Err(err),
            };
            match created {
                Ok(vm) => vm,
                Err(err) => {
                    // Roll back newly uploaded bootstrap secrets if VM creation fails.
                    self.cleanup_secrets(&name).await;
                    return Err(err);
                }
            }
        };
        vm.ensure_owned(cfg, id)?;
        match vm.state {
            State::Running | State::Starting => Ok(()),
            State::Defined | State::Ready => {
                let started = self.action(&vm, "start").await?;
                started.ensure_owned(cfg, id)?;
                if started.id == vm.id && matches!(started.state, State::Running | State::Starting)
                {
                    Ok(())
                } else {
                    Err(DeployError::Unavailable)
                }
            }
            _ => Err(DeployError::Unavailable),
        }
    }

    async fn action(&self, vm: &Vm, action: &str) -> Result<Vm, DeployError> {
        Self::decode(
            self.send(
                Method::POST,
                &format!("v1/vms/{}/actions", vm.id),
                Some(&json!({"action": action})),
            )
            .await?,
        )
        .await
    }

    pub(crate) async fn destroy(&self, cfg: &FiremageConfig, id: Uuid) -> Result<(), DeployError> {
        let name = Bootstrap::machine_name(id);
        if let Some(vm) = self.find(cfg, id).await? {
            match vm.state {
                State::Defined | State::Ready | State::Stopped | State::Failed => (),
                State::Stopping => return Err(DeployError::Unavailable),
                _ => {
                    let stopped = self.action(&vm, "stop").await?;
                    stopped.ensure_owned(cfg, id)?;
                    if stopped.id != vm.id
                        || !matches!(
                            stopped.state,
                            State::Stopped | State::Ready | State::Defined
                        )
                    {
                        return Err(DeployError::Unavailable);
                    }
                }
            }
            self.delete(&format!("v1/vms/{}", vm.id)).await?;
        }
        for suffix in ["token", "config"] {
            self.delete(&format!("v1/secrets/{name}-{suffix}")).await?;
        }
        Ok(())
    }

    pub(crate) async fn list_managed(
        &self,
        cfg: &FiremageConfig,
    ) -> Result<Vec<Uuid>, DeployError> {
        let mut ids = BTreeSet::new();
        let mut seen = 0usize;
        for page_num in 1..=MAX_LIST_PAGES {
            let page: Page = self
                .get(&format!(
                    "v1/vms/page?search=mochiba-&per_page={LIST_PAGE_SIZE}&page={page_num}"
                ))
                .await?;
            let count = page.items.len();
            seen = seen.saturating_add(count);
            for vm in page.items {
                if let Some(id) = Bootstrap::parse_machine_name(&vm.spec.name)
                    && vm.ensure_owned(cfg, id).is_ok()
                {
                    ids.insert(id);
                }
            }
            if count == 0 || seen >= page.total {
                break;
            }
        }
        Ok(ids.into_iter().collect())
    }
}

impl Vm {
    fn ensure_owned(&self, cfg: &FiremageConfig, id: Uuid) -> Result<(), DeployError> {
        if self.owner_id != cfg.owner_id
            || self.spec.name != Bootstrap::machine_name(id)
            || self.spec.environment["MOCHIBA_COMPUTE_ID"]
                .as_str()
                .and_then(|text| text.parse::<Uuid>().ok())
                != Some(id)
        {
            return Err(DeployError::Conflict);
        }
        Ok(())
    }
}
