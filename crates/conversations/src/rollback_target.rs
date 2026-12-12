use crate::{ConversationLifecycle as _, lifecycle::discard_child, recovery::fail_unstarted_child};
use gatehouse_conversation::{Conversation, SwitchTransition};
use mochiba_sessions::SessionAdmission as _;
use mochiba_state::{Gatehouse, Principal, ServerError};

pub(super) async fn prepare_rollback_destination(
    server: &Gatehouse,
    actor: &Principal,
    conversation: &Conversation,
    transition: &SwitchTransition,
) -> Result<(), ServerError> {
    let target = match server
        .session(actor, &transition.destination.to_string())
        .await
    {
        Ok(record) => record.value,
        Err(ServerError::NotFound) => return Ok(()),
        Err(error) => return Err(error),
    };
    if matches!(target.status.as_str(), "failed" | "stopped" | "completed") {
        return Ok(());
    }
    if target.status == "preparing" {
        return fail_unstarted_child(server, actor, transition.destination).await;
    }
    let sequence = server
        .dispatch_lifecycle(
            &conversation.machine_id,
            actor.actor_id,
            transition.destination,
            true,
        )
        .await?;
    server
        .await_assignment(&conversation.machine_id, sequence)
        .await?;
    if !conversation
        .children
        .iter()
        .any(|child| child.session_id == transition.destination)
    {
        discard_child(
            server,
            &conversation.machine_id,
            actor.actor_id,
            transition.destination,
        )
        .await?;
    }
    Ok(())
}
