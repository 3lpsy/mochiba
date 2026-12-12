use gatehouse_wire::{
    CommandEnvelope, CommandId, HarnessCommand, SessionId, StartSessionEnvelope, TurnId,
};
use mochiba_agent_tools_store::AgentToolContext;
use mochiba_providers::{ProviderBindings as _, ProviderLaunch as _, SessionProvider};
use mochiba_session_commands::SessionCommands as _;
use mochiba_state::{Gatehouse, SessionRecord, service::ensure_name};

use super::dispatch::ToolCallError;

pub(super) async fn resolve_child_credentials(
    server: &Gatehouse,
    ctx: &AgentToolContext,
    parent: &SessionRecord,
    account_id: Option<&str>,
    mut start: StartSessionEnvelope,
) -> Result<
    (
        StartSessionEnvelope,
        Vec<gatehouse_vault::LeaseRequest>,
        Option<SessionProvider>,
    ),
    ToolCallError,
> {
    if let Some(account_id) = account_id {
        ensure_name(account_id).map_err(ToolCallError::from_server)?;
        let (resolved, creds, binding) = server
            .resolve_provider_start(&ctx.owner_principal, start, account_id)
            .await
            .map_err(ToolCallError::from_server)?;
        start = resolved;
        return Ok((start, creds, Some(binding)));
    }
    if !parent.credential_requests.is_empty()
        && start.request.harness != parent.start.request.harness
    {
        return Err(ToolCallError::denied(
            "cross_harness_credentials",
            "explicit account_id is required when spawning a different harness",
        ));
    }
    let mut creds = parent.credential_requests.clone();
    for item in &mut creds {
        item.session_id = start.request.session_id;
    }
    server
        .ensure_unbound_credentials(&ctx.owner_principal, &creds)
        .await
        .map_err(ToolCallError::from_server)?;
    Ok((start, creds, None))
}

pub(super) async fn dispatch_initial_prompt(
    server: &Gatehouse,
    ctx: &AgentToolContext,
    child_id: SessionId,
    initial_prompt: Option<String>,
) -> Option<bool> {
    let prompt = initial_prompt.filter(|p| !p.trim().is_empty())?;
    let tagged = format!("[agent_tool origin=session:{}]\n{prompt}", ctx.session_id);
    match server
        .command(
            &ctx.owner_principal,
            CommandEnvelope {
                session_id: child_id,
                actor_id: ctx.actor_id,
                command_id: CommandId::new(),
                command: HarnessCommand::SendMessage {
                    turn_id: TurnId::new(),
                    text: tagged,
                },
            },
        )
        .await
    {
        Ok(()) => Some(true),
        Err(error) => {
            tracing::warn!(
                target: "gatehouse_server::agent_tools",
                parent = %ctx.session_id,
                child = %child_id,
                %error,
                "failed to dispatch initial_prompt to spawned child"
            );
            Some(false)
        }
    }
}
