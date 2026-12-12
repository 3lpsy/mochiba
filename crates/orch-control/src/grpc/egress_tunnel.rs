use std::sync::Arc;

use async_trait::async_trait;
use mochiba_egress_engine::{EgressError, EgressTunnelTransport, TunnelFrame};
use tokio::sync::mpsc;

use crate::ControlError;

/// Active bidirectional `TunnelFrame` stream over `OrchestratorGateway/EgressTunnel`.
pub struct EgressTunnelStream {
    pub outgoing: mpsc::Sender<TunnelFrame>,
    pub incoming: mpsc::Receiver<TunnelFrame>,
}

/// Opens dedicated mTLS bidirectional egress tunnel streams to Gatehouse.
#[async_trait]
pub trait EgressTunnelConnector: Send + Sync {
    async fn open_egress_tunnel(&self) -> Result<EgressTunnelStream, ControlError>;
}

/// Adapts an `orch-control` `EgressTunnelConnector` to `mochiba_egress_engine::EgressTunnelTransport`.
pub(crate) struct ControlTunnelTransport {
    connector: Arc<dyn EgressTunnelConnector>,
}

impl ControlTunnelTransport {
    pub(crate) fn new(connector: Arc<dyn EgressTunnelConnector>) -> Self {
        Self { connector }
    }
}

#[async_trait]
impl EgressTunnelTransport for ControlTunnelTransport {
    async fn open_tunnel(
        &self,
    ) -> Result<(mpsc::Sender<TunnelFrame>, mpsc::Receiver<TunnelFrame>), EgressError> {
        let stream =
            self.connector.open_egress_tunnel().await.map_err(|err| {
                EgressError::Upstream(format!("egress tunnel open failed: {err}"))
            })?;
        Ok((stream.outgoing, stream.incoming))
    }
}
