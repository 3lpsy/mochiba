use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use gatehouse_wire::{
    CounterMode, HarnessCapabilities, HarnessCommand, HarnessEvent, HarnessKind, ProviderSessionId,
    SessionId, TokenCounts, TurnId, UsageObservation, UsageSource,
};
use orch_driver::{
    DriverError, DriverLaunchContext, HarnessDriver, HarnessSession, ProbeReport, ProbeRequest,
};
use orch_runtime::{ExecutionBackend, RuntimeError};
use tokio::sync::Mutex;

pub struct StubDriver {
    kind: HarnessKind,
    initial_events: Vec<HarnessEvent>,
    launch_failure: Option<String>,
    launches: Mutex<Vec<DriverLaunchContext>>,
    sessions: Mutex<Vec<Arc<StubSession>>>,
}

impl StubDriver {
    pub fn new(kind: HarnessKind) -> Self {
        Self {
            kind,
            initial_events: Vec::new(),
            launch_failure: None,
            launches: Mutex::new(Vec::new()),
            sessions: Mutex::new(Vec::new()),
        }
    }

    /// Seed every launched `StubSession` with deterministic events emitted after `Ready`.
    #[must_use]
    pub fn with_events(mut self, events: impl IntoIterator<Item = HarnessEvent>) -> Self {
        self.initial_events = events.into_iter().collect();
        self
    }

    /// Inject a deterministic launch failure before creating any session.
    #[must_use]
    pub fn with_launch_failure(mut self, message: impl Into<String>) -> Self {
        self.launch_failure = Some(message.into());
        self
    }

    pub async fn launches(&self) -> Vec<DriverLaunchContext> {
        self.launches.lock().await.clone()
    }

    pub async fn last_session(&self) -> Option<Arc<StubSession>> {
        self.sessions.lock().await.last().cloned()
    }
}

#[async_trait]
impl HarnessDriver for StubDriver {
    fn kind(&self) -> HarnessKind {
        self.kind
    }

    async fn probe(
        &self,
        _backend: Arc<dyn ExecutionBackend>,
        _request: ProbeRequest,
    ) -> Result<ProbeReport, DriverError> {
        Ok(ProbeReport {
            harness: self.kind,
            executable: format!("stub-{}", self.kind),
            version: Some("test".to_owned()),
            capabilities: HarnessCapabilities {
                planning_method: None,
                is_resume_supported: true,
                is_steering_supported: true,
                is_resize_supported: false,
                models: Vec::new(),
            },
            warnings: Vec::new(),
        })
    }

    async fn launch(
        &self,
        backend: Arc<dyn ExecutionBackend>,
        context: DriverLaunchContext,
    ) -> Result<Arc<dyn HarnessSession>, DriverError> {
        context.ensure_valid()?;
        if !context
            .options
            .runtime
            .required
            .is_subset(&backend.capabilities())
        {
            return Err(DriverError::Runtime(RuntimeError::Unsupported(
                "required runtime capability",
            )));
        }
        if let Some(message) = &self.launch_failure {
            return Err(DriverError::Runtime(RuntimeError::Backend(message.clone())));
        }
        self.launches.lock().await.push(context.clone());
        let session = Arc::new(StubSession::new(context.session_id, self.kind));
        for event in &self.initial_events {
            session.push_event(event.clone()).await;
        }
        self.sessions.lock().await.push(session.clone());
        Ok(session)
    }
}

pub struct StubSession {
    session_id: SessionId,
    harness: HarnessKind,
    commands: Mutex<Vec<HarnessCommand>>,
    events: Mutex<VecDeque<Result<HarnessEvent, DriverError>>>,
    is_terminated: AtomicBool,
}

impl StubSession {
    pub fn new(session_id: SessionId, harness: HarnessKind) -> Self {
        let provider_session_id = ProviderSessionId::parse(format!("stub-{session_id}")).unwrap();
        Self {
            session_id,
            harness,
            commands: Mutex::new(Vec::new()),
            events: Mutex::new(VecDeque::from([Ok(HarnessEvent::Ready {
                provider_session_id,
                capabilities: HarnessCapabilities {
                    planning_method: None,
                    is_resume_supported: true,
                    is_steering_supported: true,
                    is_resize_supported: false,
                    models: Vec::new(),
                },
            })])),
            is_terminated: AtomicBool::new(false),
        }
    }

    pub async fn commands(&self) -> Vec<HarnessCommand> {
        self.commands.lock().await.clone()
    }

    pub async fn push_event(&self, event: HarnessEvent) {
        self.events.lock().await.push_back(Ok(event));
    }

    /// Queue a deterministic native token usage observation for `turn_id`.
    pub async fn push_usage(&self, turn_id: TurnId, input_tokens: u64, output_tokens: u64) {
        let source = match self.harness {
            HarnessKind::Acp => UsageSource::Acp,
            HarnessKind::Claude => UsageSource::Claude,
            HarnessKind::Codex => UsageSource::Codex,
            HarnessKind::OpenCode => UsageSource::OpenCode,
            HarnessKind::Antigravity => UsageSource::Endpoint,
        };
        self.push_event(HarnessEvent::UsageObserved {
            turn_id,
            observation: UsageObservation {
                source,
                scope_id: format!("stub-{}", self.session_id),
                epoch: "turn".to_owned(),
                mode: CounterMode::Delta,
                is_final: true,
                tokens: TokenCounts {
                    input: Some(input_tokens),
                    output: Some(output_tokens),
                    ..TokenCounts::default()
                },
            },
        })
        .await;
    }

    pub async fn push_error(&self, error: DriverError) {
        self.events.lock().await.push_back(Err(error));
    }

    pub fn is_terminated(&self) -> bool {
        self.is_terminated.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl HarnessSession for StubSession {
    fn harness(&self) -> HarnessKind {
        self.harness
    }

    fn session_id(&self) -> SessionId {
        self.session_id
    }

    async fn send(&self, command: HarnessCommand) -> Result<(), DriverError> {
        let is_terminate = matches!(command, HarnessCommand::Terminate);
        self.commands.lock().await.push(command);
        if is_terminate {
            self.is_terminated.store(true, Ordering::SeqCst);
        }
        Ok(())
    }

    async fn next_event(&self) -> Result<Option<HarnessEvent>, DriverError> {
        self.events.lock().await.pop_front().transpose()
    }

    async fn ensure_terminated(&self) -> Result<(), DriverError> {
        self.is_terminated.store(true, Ordering::SeqCst);
        Ok(())
    }
}
