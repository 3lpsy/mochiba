use std::collections::VecDeque;
use std::time::Duration;

use gatehouse_wire::{ApprovalPolicy as GatehouseApprovalPolicy, ProviderSessionId};
use orch_codex_wire::{
    ApprovalPolicy, IncomingMessage, InitializeParams, InitializeResponse, ModelListParams,
    ModelListResponse, RpcId, RpcNotification, RpcRequest, SandboxMode, ThreadConfig,
    ThreadResponse, ThreadResumeParams, ThreadStartParams,
};
use orch_driver::{DriverError, DriverLaunchContext};

use crate::protocol::Protocol;
use crate::version::{CLIENT_VERSION, ensure_supported, harness, user_agent_version};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) struct Bootstrap {
    pub(crate) provider_session_id: ProviderSessionId,
    pub(crate) models: Vec<String>,
    pub(crate) controls: crate::session::ControlState,
    pub(crate) backlog: VecDeque<IncomingMessage>,
}

#[tracing::instrument(skip_all, fields(session_id = %context.session_id))]
pub(crate) async fn bootstrap(
    protocol: &Protocol,
    context: &DriverLaunchContext,
    cwd: String,
) -> Result<Bootstrap, DriverError> {
    if context.options.approval_policy == GatehouseApprovalPolicy::Auto {
        return Err(DriverError::context(
            "approval_policy",
            "Codex does not support Auto permissions",
        ));
    }
    let mut backlog = VecDeque::new();
    initialize(protocol, &mut backlog)
        .await
        .map_err(|error| handshake_failure("initialize", error))?;
    let catalog = list_models(protocol, &mut backlog)
        .await
        .map_err(|error| handshake_failure("model/list", error))?;
    let mut models = catalog.models();
    if let Some(endpoint) = &context.options.provider_endpoint {
        models.clone_from(&endpoint.models);
        if let Some(model) = &context.options.model
            && !models.contains(model)
        {
            models.truncate(999);
            models.push(model.clone());
        }
    }
    let controls = crate::session::ControlState::new(&catalog, &context.options, &cwd);
    if context.options.is_plan_requested && controls.model.is_none() {
        return Err(DriverError::context(
            "model",
            "Codex plan mode requires a selected model",
        ));
    }
    let provider_session_id = start_thread(protocol, context, cwd, &mut backlog)
        .await
        .map_err(|error| handshake_failure("thread/start_or_resume", error))?;
    Ok(Bootstrap {
        provider_session_id,
        models,
        controls,
        backlog,
    })
}

async fn initialize(
    protocol: &Protocol,
    backlog: &mut VecDeque<IncomingMessage>,
) -> Result<(), DriverError> {
    let id = RpcId::Integer(1);
    protocol
        .send(
            &RpcRequest::new(
                "initialize",
                id.clone(),
                InitializeParams::new(CLIENT_VERSION).map_err(protocol_error)?,
            )
            .map_err(protocol_error)?,
        )
        .await?;
    let response = protocol.response(&id, backlog, HANDSHAKE_TIMEOUT).await?;
    let response = InitializeResponse::parse(response).map_err(protocol_error)?;
    // The binary can change after the probe, so the running server's version is held to the range too.
    ensure_supported(&user_agent_version(&response.user_agent)?)?;
    protocol
        .send(&RpcNotification::new("initialized", serde_json::json!({})).map_err(protocol_error)?)
        .await
}

async fn list_models(
    protocol: &Protocol,
    backlog: &mut VecDeque<IncomingMessage>,
) -> Result<ModelListResponse, DriverError> {
    let id = RpcId::Integer(2);
    protocol
        .send(
            &RpcRequest::new("model/list", id.clone(), ModelListParams::default())
                .map_err(protocol_error)?,
        )
        .await?;
    ModelListResponse::parse(protocol.response(&id, backlog, HANDSHAKE_TIMEOUT).await?)
        .map_err(protocol_error)
}

async fn start_thread(
    protocol: &Protocol,
    context: &DriverLaunchContext,
    cwd: String,
    backlog: &mut VecDeque<IncomingMessage>,
) -> Result<ProviderSessionId, DriverError> {
    let id = RpcId::Integer(3);
    let approval_policy = approval_policy(context.options.approval_policy);
    let config = ThreadConfig::writable_roots(context.options.additional_directories.clone());
    let request = if let Some(provider_id) = &context.resume_provider_session_id {
        let params = ThreadResumeParams {
            thread_id: provider_id.as_str().to_owned(),
            model: context.options.model.clone(),
            approval_policy,
            cwd,
            sandbox: sandbox_mode(context.options.approval_policy),
            config,
        };
        params.ensure_valid().map_err(protocol_error)?;
        serde_json::to_value(
            RpcRequest::new("thread/resume", id.clone(), params).map_err(protocol_error)?,
        )
        .map_err(protocol_error)?
    } else {
        let params = ThreadStartParams {
            model: context.options.model.clone(),
            approval_policy,
            cwd,
            sandbox: sandbox_mode(context.options.approval_policy),
            service_name: "gatehouse".to_owned(),
            config,
        };
        params.ensure_valid().map_err(protocol_error)?;
        serde_json::to_value(
            RpcRequest::new("thread/start", id.clone(), params).map_err(protocol_error)?,
        )
        .map_err(protocol_error)?
    };
    protocol.send(&request).await?;
    let response = ThreadResponse::parse(protocol.response(&id, backlog, HANDSHAKE_TIMEOUT).await?)
        .map_err(protocol_error)?;
    ProviderSessionId::parse(response.thread.id).map_err(DriverError::from)
}

pub(crate) fn approval_policy(policy: GatehouseApprovalPolicy) -> ApprovalPolicy {
    match policy {
        GatehouseApprovalPolicy::Untrusted => ApprovalPolicy::Untrusted,
        GatehouseApprovalPolicy::OnRequest
        | GatehouseApprovalPolicy::OnFailure
        | GatehouseApprovalPolicy::Auto => ApprovalPolicy::OnRequest,
        GatehouseApprovalPolicy::Never | GatehouseApprovalPolicy::FullAccess => {
            ApprovalPolicy::Never
        }
    }
}

fn protocol_error(error: impl std::fmt::Display) -> DriverError {
    DriverError::protocol(harness(), error.to_string())
}

// Stage and category are safe; a provider response may contain prompts or credentials.
fn handshake_failure(operation: &'static str, error: DriverError) -> DriverError {
    let reason = match &error {
        DriverError::Timeout(_) => "provider_timeout",
        DriverError::Runtime(_) => "runtime_failure",
        _ => "provider_protocol_failure",
    };
    tracing::warn!(operation, reason, "Codex startup handshake failed");
    error
}

fn sandbox_mode(policy: GatehouseApprovalPolicy) -> SandboxMode {
    if policy == GatehouseApprovalPolicy::FullAccess {
        SandboxMode::DangerFullAccess
    } else {
        SandboxMode::WorkspaceWrite
    }
}
