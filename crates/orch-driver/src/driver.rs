use std::sync::Arc;

use async_trait::async_trait;
use gatehouse_wire::HarnessKind;
use orch_runtime::ExecutionBackend;

use crate::{DriverError, DriverLaunchContext, HarnessSession, ProbeReport, ProbeRequest};

#[async_trait]
pub trait HarnessDriver: Send + Sync {
    fn kind(&self) -> HarnessKind;

    async fn probe(
        &self,
        backend: Arc<dyn ExecutionBackend>,
        request: ProbeRequest,
    ) -> Result<ProbeReport, DriverError>;

    async fn launch(
        &self,
        backend: Arc<dyn ExecutionBackend>,
        context: DriverLaunchContext,
    ) -> Result<Arc<dyn HarnessSession>, DriverError>;
}
