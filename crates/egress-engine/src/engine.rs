use std::collections::BTreeSet;
use std::net::IpAddr;
use std::sync::Arc;

use gatehouse_wire::{
    EgressPlacement, EgressSimulateRequest, EgressSimulateResult, NetworkPolicy,
    ResolvedEgressBinding, SessionId,
};
use tokio::sync::{RwLock, mpsc};

use crate::local_listeners::{LocalEgressListeners, LocalListenerConfig, start_local_listeners};
use crate::resolver::EgressResolver;
use crate::{
    CompiledEgressPolicy, EgressError, EgressEventSink, PromptDecider, SecretResolver,
    SessionCaBundle, TunnelFrame, compile_policy, simulate_policy, tunnel,
};

/// Active per-session egress state shared across proxy listeners and tunnel handlers.
#[derive(Debug)]
pub struct EgressSessionContext {
    pub session_id: SessionId,
    pub policy: Arc<RwLock<CompiledEgressPolicy>>,
    pub bindings: Vec<ResolvedEgressBinding>,
    pub session_ca: Option<Arc<SessionCaBundle>>,
    pub placement: EgressPlacement,
    pub upstream_ca_pems: Vec<String>,
    pub prompt_timeout_seconds: u32,
    pub policy_label: Option<String>,
}

/// Unified dual-placement egress engine shared by Tier 1 orchestrators and Tier 2 Gatehouse.
pub struct EgressEngine {
    secrets: Arc<dyn SecretResolver>,
    sink: Arc<dyn EgressEventSink>,
    prompts: Option<Arc<dyn PromptDecider>>,
}

impl EgressEngine {
    pub fn new(
        secrets: Arc<dyn SecretResolver>,
        sink: Arc<dyn EgressEventSink>,
        prompts: Option<Arc<dyn PromptDecider>>,
    ) -> Self {
        Self {
            secrets,
            sink,
            prompts,
        }
    }

    pub fn secrets(&self) -> &Arc<dyn SecretResolver> {
        &self.secrets
    }

    pub fn sink(&self) -> &Arc<dyn EgressEventSink> {
        &self.sink
    }

    pub fn prompts(&self) -> Option<&Arc<dyn PromptDecider>> {
        self.prompts.as_ref()
    }

    pub fn compile_policy(
        &self,
        policy: NetworkPolicy,
    ) -> Result<CompiledEgressPolicy, EgressError> {
        compile_policy(policy)
    }

    pub fn simulate(
        &self,
        policy: &CompiledEgressPolicy,
        request: &EgressSimulateRequest,
    ) -> EgressSimulateResult {
        simulate_policy(policy, request)
    }

    /// Starts Tier 1 local orchestrator egress listeners for one supervised session.
    pub async fn start_local_listeners(
        self: &Arc<Self>,
        context: Arc<EgressSessionContext>,
        config: LocalListenerConfig,
        resolver: Option<Arc<dyn EgressResolver>>,
        host_ips: Option<BTreeSet<IpAddr>>,
    ) -> Result<LocalEgressListeners, EgressError> {
        start_local_listeners(Arc::clone(self), context, config, resolver, host_ips).await
    }
}

/// Serves multiplexed Tier 2 egress tunnel frames against an `EgressEngine` and session context.
pub async fn serve_egress_tunnel(
    engine: Arc<EgressEngine>,
    context: Arc<EgressSessionContext>,
    incoming: mpsc::Receiver<TunnelFrame>,
    outgoing: mpsc::Sender<TunnelFrame>,
) -> Result<(), EgressError> {
    tunnel::serve_tunnel_default(engine, context, incoming, outgoing).await
}
