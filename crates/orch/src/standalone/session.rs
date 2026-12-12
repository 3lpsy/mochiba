use std::collections::BTreeSet;
use std::path::PathBuf;

use gatehouse_wire::{
    ActorId, CommandEnvelope, CommandId, ExecutionTarget, HarnessCommand, HarnessEvent,
    HarnessOptions, ProfileId, SessionAction, SessionId, SessionStatus, StartSessionEnvelope,
    StartSessionRequest, TurnId,
};
use orch_core::SessionManager;

use super::prompts::{attention_command, input_error, load_assets};
use crate::OrchestratorError;
use gatehouse_cli::RunArgs;

pub(super) async fn run_session(
    manager: &SessionManager,
    profile_id: ProfileId,
    workspace: PathBuf,
    execution: ExecutionTarget,
    args: RunArgs,
) -> Result<(), OrchestratorError> {
    manager.ensure_reconciled().await?;
    let actor_id = ActorId::new();
    let session_id = SessionId::new();
    let policy = args.approval_policy.into();
    let envelope = StartSessionEnvelope {
        actor_id,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id,
            owner_id: actor_id,
            profile_id,
            harness: args.harness,
            workspace: workspace.to_string_lossy().into_owned(),
            execution,
            options: HarnessOptions {
                is_plan_requested: false,
                provider_id: None,
                provider_endpoint: None,
                provider_bedrock: None,
                runtime: gatehouse_wire::RuntimeConstraints {
                    required: args.required_capabilities.iter().copied().collect(),
                    network: args.network.into(),
                },
                model: args.model,
                approval_policy: policy,
                allowed_approval_policies: BTreeSet::from([policy]),
                max_turns: args.max_turns,
                additional_directories: args.additional_directories,
                acp_agent_id: args.acp_agent,
            },
            assets: load_assets(args.asset_manifest.as_deref())?,
            allowed_actions: allowed_actions(),
        },
    };
    let credentials =
        super::credentials::session_credentials(&envelope, &args.credential_environment)
            .map_err(|error| input_error(error.to_string()))?;
    match credentials {
        Some(credentials) => {
            manager
                .start_with_credentials(envelope, credentials.broker, credentials.secrets)
                .await?
        }
        None => manager.start(envelope).await?,
    };
    let result = drive_turn(manager, actor_id, session_id, args.prompt, args.interactive).await;
    let cleanup = manager.ensure_stopped().await;
    result.and_then(|()| cleanup.map_err(Into::into))
}

async fn drive_turn(
    manager: &SessionManager,
    actor_id: ActorId,
    session_id: SessionId,
    prompt: String,
    interactive: bool,
) -> Result<(), OrchestratorError> {
    let turn_id = TurnId::new();
    send(
        manager,
        actor_id,
        session_id,
        HarnessCommand::SendMessage {
            turn_id,
            text: prompt,
        },
    )
    .await?;
    let mut failure = None;
    loop {
        let event = tokio::select! {
            result = manager.next_event(actor_id, session_id) => result?,
            signal = tokio::signal::ctrl_c() => {
                signal.map_err(|error| input_error(format!("could not listen for Ctrl-C: {error}")))?;
                break;
            }
        };
        let Some(event) = event else {
            failure = Some("the harness stream ended before completing the requested turn");
            break;
        };
        println!("{}", serde_json::to_string(&event)?);
        if let Some(command) = attention_command(&event.event, interactive).await? {
            send(manager, actor_id, session_id, command).await?;
        }
        if is_turn_finished(&event.event, turn_id) {
            if matches!(
                event.event,
                HarnessEvent::TurnCompleted {
                    is_success: false,
                    ..
                } | HarnessEvent::Status {
                    status: SessionStatus::Failed | SessionStatus::Disconnected
                }
            ) {
                failure = Some("the harness failed to complete the requested turn");
            }
            break;
        }
    }
    send(manager, actor_id, session_id, HarnessCommand::Terminate).await?;
    failure.map_or(Ok(()), |message| Err(input_error(message)))
}

async fn send(
    manager: &SessionManager,
    actor_id: ActorId,
    session_id: SessionId,
    command: HarnessCommand,
) -> Result<(), OrchestratorError> {
    manager
        .send_command(CommandEnvelope {
            command_id: CommandId::new(),
            session_id,
            actor_id,
            command,
        })
        .await?;
    Ok(())
}

fn allowed_actions() -> BTreeSet<SessionAction> {
    BTreeSet::from([
        SessionAction::Start,
        SessionAction::SendInput,
        SessionAction::Observe,
        SessionAction::RespondApproval,
        SessionAction::Interrupt,
        SessionAction::Terminate,
    ])
}

fn is_turn_finished(event: &HarnessEvent, turn_id: TurnId) -> bool {
    matches!(event, HarnessEvent::TurnCompleted { turn_id: observed, .. } if *observed == turn_id)
        || matches!(
            event,
            HarnessEvent::Status {
                status: SessionStatus::Completed
                    | SessionStatus::Failed
                    | SessionStatus::Disconnected
            }
        )
}
