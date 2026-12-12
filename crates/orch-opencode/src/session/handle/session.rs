use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use gatehouse_wire::{
    HarnessCapabilities, HarnessCommand, HarnessEvent, HarnessKind, ProviderSessionId, SessionId,
};
use orch_driver::{DriverError, HarnessSession};
use orch_opencode_wire::ModelRef;
use orch_runtime::{ExecutionBackend, RunningProcess};
use tokio::sync::{Mutex, Notify};

use super::events::EventState;
use crate::OpenCodeConfig;
use crate::http::{OpenCodeHttp, SseStream};
use crate::session::state::MappingState;

pub(crate) struct SessionParts {
    pub(crate) is_plan_requested: bool,
    pub(crate) allowed_policies: BTreeSet<gatehouse_wire::ApprovalPolicy>,
    pub(crate) session_id: SessionId,
    pub(crate) provider_id: ProviderSessionId,
    pub(crate) directory: String,
    pub(crate) model: Option<ModelRef>,
    pub(crate) is_model_defaulted: bool,
    pub(crate) efforts: BTreeMap<String, Vec<gatehouse_wire::Effort>>,
    pub(crate) capabilities: HarnessCapabilities,
    pub(crate) registered_models: Option<Vec<String>>,
    pub(crate) config: OpenCodeConfig,
    pub(crate) backend: Arc<dyn ExecutionBackend>,
    pub(crate) process: Arc<dyn RunningProcess>,
    pub(crate) http: Arc<OpenCodeHttp>,
    pub(crate) stream: SseStream,
}

pub(crate) struct OpenCodeSession {
    pub(in crate::session) is_plan_supported: bool,
    pub(in crate::session) allowed_policies: BTreeSet<gatehouse_wire::ApprovalPolicy>,
    pub(in crate::session) session_id: SessionId,
    pub(in crate::session) provider_id: ProviderSessionId,
    pub(in crate::session) directory: String,
    pub(in crate::session) model: Mutex<Option<ModelRef>>,
    pub(in crate::session) efforts: BTreeMap<String, Vec<gatehouse_wire::Effort>>,
    pub(in crate::session) effort: Mutex<Option<gatehouse_wire::Effort>>,
    pub(in crate::session) model_events: Mutex<VecDeque<HarnessEvent>>,
    pub(in crate::session) model_changed: Notify,
    pub(in crate::session) is_model_requested: AtomicBool,
    pub(in crate::session) registered_models: Option<Vec<String>>,
    pub(in crate::session) config: OpenCodeConfig,
    pub(in crate::session) backend: Arc<dyn ExecutionBackend>,
    pub(in crate::session) process: Arc<dyn RunningProcess>,
    pub(in crate::session) http: Arc<OpenCodeHttp>,
    pub(in crate::session) mapping: Mutex<MappingState>,
    pub(super) events: Mutex<EventState>,
    pub(super) closed: Notify,
    pub(in crate::session) is_closed: AtomicBool,
    pub(in crate::session) termination: Mutex<bool>,
}

impl OpenCodeSession {
    pub(crate) fn new(parts: SessionParts) -> Self {
        let ready = HarnessEvent::Ready {
            provider_session_id: parts.provider_id.clone(),
            capabilities: parts.capabilities.clone(),
        };
        let controls = HarnessEvent::ControlsAvailable {
            model_efforts: parts.efforts.clone(),
            approval_policies: if parts
                .http
                .is_permission_update_supported
                .load(Ordering::SeqCst)
            {
                vec![
                    gatehouse_wire::ApprovalPolicy::OnRequest,
                    gatehouse_wire::ApprovalPolicy::OnFailure,
                    gatehouse_wire::ApprovalPolicy::Untrusted,
                    gatehouse_wire::ApprovalPolicy::Never,
                    gatehouse_wire::ApprovalPolicy::FullAccess,
                ]
            } else {
                vec![]
            },
        };
        let mut pending = VecDeque::from([ready]);
        if parts.is_plan_requested {
            pending.push_back(HarnessEvent::PlanModeChanged { enabled: true });
        }
        if parts
            .http
            .is_permission_update_supported
            .load(Ordering::SeqCst)
            || !parts.efforts.is_empty()
        {
            pending.push_back(controls);
        }
        Self {
            is_plan_supported: parts.capabilities.planning_method.is_some(),
            allowed_policies: parts.allowed_policies,
            session_id: parts.session_id,
            provider_id: parts.provider_id,
            directory: parts.directory,
            model: Mutex::new(parts.model),
            efforts: parts.efforts,
            effort: Mutex::new(None),
            model_events: Mutex::new(VecDeque::new()),
            model_changed: Notify::new(),
            is_model_requested: AtomicBool::new(parts.is_model_defaulted),
            registered_models: parts.registered_models,
            config: parts.config,
            backend: parts.backend,
            process: parts.process,
            http: parts.http,
            mapping: Mutex::new(MappingState::new(parts.is_plan_requested)),
            events: Mutex::new(EventState {
                stream: Some(parts.stream),
                pending,
                reconnects: 0,
            }),
            closed: Notify::new(),
            is_closed: AtomicBool::new(false),
            termination: Mutex::new(false),
        }
    }
}

#[async_trait]
impl HarnessSession for OpenCodeSession {
    fn harness(&self) -> HarnessKind {
        HarnessKind::OpenCode
    }

    fn session_id(&self) -> SessionId {
        self.session_id
    }

    async fn send(&self, command: HarnessCommand) -> Result<(), DriverError> {
        self.send_command(command).await
    }

    async fn next_event(&self) -> Result<Option<HarnessEvent>, DriverError> {
        self.receive().await
    }

    async fn suspend(&self) -> Result<(), DriverError> {
        self.process
            .signal(orch_runtime::ProcessSignal::Suspend)
            .await
            .map_err(DriverError::from)
    }

    async fn resume(&self) -> Result<(), DriverError> {
        self.process
            .signal(orch_runtime::ProcessSignal::Resume)
            .await
            .map_err(DriverError::from)
    }

    async fn ensure_terminated(&self) -> Result<(), DriverError> {
        self.terminate().await
    }
}
