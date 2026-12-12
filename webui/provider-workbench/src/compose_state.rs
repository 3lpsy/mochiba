use gatehouse_wire::{CommandId, RequestId, SessionId, TurnId};
use std::collections::BTreeMap;

#[derive(Clone, Default)]
pub struct PendingCommands(pub BTreeMap<SessionId, PendingCommand>);
#[derive(Clone)]
pub struct PendingCommand {
    pub text: String,
    pub images: Vec<RequestId>,
    pub command_id: CommandId,
    pub turn_id: TurnId,
}
impl PendingCommands {
    pub fn get_or_insert(
        &mut self,
        session: SessionId,
        text: &str,
        images: Vec<RequestId>,
    ) -> PendingCommand {
        if let Some(pending) = self.0.get(&session)
            && pending.text == text
            && pending.images == images
        {
            return pending.clone();
        }
        let pending = PendingCommand {
            text: text.into(),
            images,
            command_id: CommandId::new(),
            turn_id: TurnId::new(),
        };
        self.0.insert(session, pending.clone());
        pending
    }
}

#[cfg(test)]
mod tests {
    use super::PendingCommands;
    use gatehouse_wire::{RequestId, SessionId};

    #[test]
    fn ambiguous_command_retry_preserves_identity_until_payload_changes() {
        let mut pending = PendingCommands::default();
        let session = SessionId::new();
        let images = vec![RequestId::new()];
        let first = pending.get_or_insert(session, "Inspect image", images.clone());
        let retry = pending.get_or_insert(session, "Inspect image", images.clone());
        assert_eq!(first.command_id, retry.command_id);
        assert_eq!(first.turn_id, retry.turn_id);
        let edited = pending.get_or_insert(session, "Inspect updated image", images);
        assert_ne!(first.command_id, edited.command_id);
        assert_ne!(first.turn_id, edited.turn_id);
    }
}
