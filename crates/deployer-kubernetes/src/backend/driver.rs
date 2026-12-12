use async_trait::async_trait;
use deployer::{Backend, Bootstrap, DeployError};
use uuid::Uuid;

use super::namespace::Namespace;
use crate::KubernetesConfig;

#[async_trait]
impl Backend for KubernetesConfig {
    async fn provision(&self, id: Uuid, bootstrap: &Bootstrap) -> Result<(), DeployError> {
        bootstrap.ensure_zero_secret()?;
        let namespace = Namespace::connect(self).await?;
        namespace.provision(self, id, bootstrap).await
    }

    async fn destroy(&self, id: Uuid) -> Result<(), DeployError> {
        let namespace = Namespace::connect(self).await?;
        namespace.destroy(id).await
    }

    async fn list_managed(&self) -> Result<Vec<Uuid>, DeployError> {
        let namespace = Namespace::connect(self).await?;
        namespace.list_managed().await
    }
}
