use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use gatehouse_wire::{
    ApprovalPolicy, HarnessEvent, ImageAttachment, ProviderSessionId, RequestId, SessionId, TurnId,
};
use orch_acp_wire::{Id, ModelSelector, Permission};
use orch_driver::{DriverError, DriverLaunchContext};
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::driver::capabilities;
use crate::handshake::Started;
use crate::transport::{HARNESS, Transport, invalid};

pub(crate) const MAX_PENDING_PERMISSIONS: usize = 32;

pub(crate) struct AcpSession {
    pub io: Transport,
    pub provider: ProviderSessionId,
    pub id: SessionId,
    pub grace: Duration,
    pub images: bool,
    pub supports_plan: bool,
    pub state: Mutex<SessionState>,
}

pub(crate) struct SessionState {
    pub turn: Option<(TurnId, i64)>,
    pub cancelling: bool,
    pub permissions: BTreeMap<RequestId, Permission>,
    pub policy: ApprovalPolicy,
    pub models: ModelSelector,
    pub pending_control: Option<(i64, Control)>,
    pub next: i64,
    pub remaining: Option<u32>,
    pub queued: VecDeque<HarnessEvent>,
}

pub(crate) enum Control {
    Model(String),
    Plan(bool),
}

impl AcpSession {
    pub fn new(io: Transport, ctx: &DriverLaunchContext, start: Started, grace: Duration) -> Self {
        let mut caps = capabilities(&start.capabilities, start.models.values.clone());
        caps.planning_method = start
            .supports_plan
            .then_some(gatehouse_wire::PlanningMethod::PermissionMode);
        let mut queued = VecDeque::from([HarnessEvent::Ready {
            provider_session_id: start.id.clone(),
            capabilities: caps,
        }]);
        if ctx.options.is_plan_requested {
            queued.push_back(HarnessEvent::PlanModeChanged { enabled: true });
        }
        if !start.models.values.is_empty() {
            queued.push_back(HarnessEvent::ModelsAvailable {
                models: start.models.values.clone(),
            });
        }
        if let Some(model) = start.models.current.clone() {
            queued.push_back(HarnessEvent::ModelChanged { model });
        }
        Self {
            io,
            provider: start.id,
            id: ctx.session_id,
            grace,
            images: start.capabilities.supports_images,
            supports_plan: start.supports_plan,
            state: Mutex::new(SessionState {
                turn: None,
                cancelling: false,
                permissions: BTreeMap::new(),
                policy: ctx.options.approval_policy,
                models: start.models,
                pending_control: None,
                next: 6,
                remaining: ctx.options.max_turns,
                queued,
            }),
        }
    }

    pub(super) async fn prompt(
        &self,
        turn: TurnId,
        text: String,
        images: Vec<ImageAttachment>,
    ) -> Result<(), DriverError> {
        if !images.is_empty() && !self.images {
            return Err(DriverError::Unsupported {
                harness: HARNESS,
                operation: "image prompts",
            });
        }
        let mut state = self.state.lock().await;
        if state.turn.is_some() || state.pending_control.is_some() || state.remaining == Some(0) {
            return Err(invalid(
                "turn already active, control pending or turn limit reached",
            ));
        }
        let mut prompt = Vec::new();
        if !text.is_empty() {
            prompt.push(json!({"type": "text", "text": text}));
        }
        for img in images {
            prompt.push(
                json!({"type": "image", "mimeType": img.media_type, "data": img.data_base64}),
            );
        }
        let id = state.next_id()?;
        self.io
            .request(
                id,
                "session/prompt",
                json!({"sessionId": self.provider.as_str(), "prompt": prompt}),
            )
            .await?;
        state.turn = Some((turn, id));
        state.cancelling = false;
        if let Some(limit) = &mut state.remaining {
            *limit -= 1;
        }
        Ok(())
    }

    pub(super) async fn response(
        &self,
        id: Id,
        result: Option<Value>,
    ) -> Result<HarnessEvent, DriverError> {
        let mut state = self.state.lock().await;
        if let Some((turn, request)) = state.turn
            && id == Id::Number(request)
        {
            state.turn = None;
            state.permissions.clear();
            let reason = result.as_ref().and_then(|v| v["stopReason"].as_str());
            let completed = HarnessEvent::TurnCompleted {
                turn_id: turn,
                is_success: matches!(reason, Some("end_turn")),
                summary: match reason {
                    Some("end_turn") => None,
                    Some("cancelled") => Some("Cancelled".into()),
                    Some("max_tokens" | "max_turn_requests") => {
                        Some("Provider limit reached".into())
                    }
                    _ => Some("ACP agent could not complete the turn".into()),
                },
            };
            if let Some(payload) = result.as_ref()
                && let Some(observation) =
                    crate::usage::parse_observation(payload, turn, self.provider.as_str(), true)?
            {
                state.queued.push_back(completed);
                return Ok(HarnessEvent::UsageObserved {
                    turn_id: turn,
                    observation,
                });
            }
            return Ok(completed);
        }
        if state
            .pending_control
            .as_ref()
            .is_some_and(|(n, _)| id == Id::Number(*n))
        {
            let (_, control) = state
                .pending_control
                .take()
                .ok_or_else(|| invalid("missing pending control"))?;
            if result.is_some() {
                return Ok(match control {
                    Control::Model(model) => {
                        state.models.current = Some(model.clone());
                        HarnessEvent::ModelChanged { model }
                    }
                    Control::Plan(enabled) => HarnessEvent::PlanModeChanged { enabled },
                });
            }
            return Ok(HarnessEvent::Error {
                code: "controls_rejected".into(),
                message: "ACP agent rejected the requested session setting".into(),
                is_retryable: false,
            });
        }
        Err(invalid("unrecognized ACP response ID"))
    }

    pub(super) async fn permission(
        &self,
        id: Id,
        params: &Value,
    ) -> Result<Option<HarnessEvent>, DriverError> {
        let mut state = self.state.lock().await;
        let turn = state.turn.map(|(turn, _)| turn);
        if params["sessionId"] != self.provider.as_str()
            || turn.is_none()
            || state.cancelling
            || state.permissions.len() >= MAX_PENDING_PERMISSIONS
        {
            self.io
                .reply(&id, json!({"outcome": {"outcome": "cancelled"}}))
                .await?;
            return Ok(None);
        }
        let permission = Permission::parse(id.clone(), params)
            .map_err(|_| invalid("invalid ACP permission request"))?;
        if matches!(
            state.policy,
            ApprovalPolicy::Untrusted | ApprovalPolicy::Never | ApprovalPolicy::FullAccess
        ) {
            let allowed = state.policy == ApprovalPolicy::FullAccess;
            self.io
                .reply(&id, permission.result_with_session(allowed, false))
                .await?;
            return Ok(None);
        }
        if state.permissions.values().any(|p| p.rpc_id == id) {
            return Err(invalid("duplicate ACP permission request"));
        }
        let request_id = RequestId::new();
        let summary = permission.summary.clone();
        let details = permission.details.clone();
        state.permissions.insert(request_id, permission);
        Ok(Some(HarnessEvent::ApprovalRequested {
            request_id,
            turn_id: turn,
            summary,
            details,
        }))
    }
}

impl SessionState {
    pub(super) fn next_id(&mut self) -> Result<i64, DriverError> {
        let id = self.next;
        self.next = id
            .checked_add(1)
            .ok_or_else(|| invalid("ACP request limit reached"))?;
        Ok(id)
    }
}
