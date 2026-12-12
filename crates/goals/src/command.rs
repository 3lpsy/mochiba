use crate::grants::ensure_goal_command;
use gatehouse_wire::CommandEnvelope;
use mochiba_session_commands::SessionCommands as _;
use mochiba_state::{Gatehouse, Principal, ServerError};

pub(super) async fn command_for_goal(
    server: &Gatehouse,
    actor: &Principal,
    envelope: CommandEnvelope,
    goal: gatehouse_wire::RequestId,
) -> Result<(), ServerError> {
    let _guard = server.mutation.lock().await;
    ensure_goal_command(server, actor, &envelope, goal).await?;
    server.dispatch_command(actor, envelope, Vec::new()).await
}
