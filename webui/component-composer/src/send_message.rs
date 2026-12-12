use gatehouse_webui_api::{ApiError, Client};
use gatehouse_wire::{ActorId, CommandEnvelope, HarnessCommand, RequestId, SessionId};
use mochiba_webui_provider_workbench::PendingCommand;

pub async fn send(
    client: &Client,
    actor: ActorId,
    session: SessionId,
    pending: &PendingCommand,
    attachment_ids: &[RequestId],
) -> Result<(), ApiError> {
    if attachment_ids.is_empty() {
        client
            .command(&CommandEnvelope {
                command_id: pending.command_id,
                actor_id: actor,
                session_id: session,
                command: HarnessCommand::SendMessage {
                    turn_id: pending.turn_id,
                    text: pending.text.clone(),
                },
            })
            .await?;
        return Ok(());
    }
    client
        .post::<serde_json::Value>(
            &format!("/api/v1/sessions/{session}/messages"),
            &serde_json::json!({
                "command_id": pending.command_id,
                "turn_id": pending.turn_id,
                "text": pending.text,
                "attachment_ids": attachment_ids,
                "stage_attachments": true,
            }),
        )
        .await?;
    Ok(())
}
