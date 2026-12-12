use crate::{ClientMessage, ControlError, Heartbeat};
use gatehouse_wire::EnsureValid;

impl Heartbeat {
    pub fn ensure_valid(&self) -> Result<(), ControlError> {
        if let Some(report) = &self.runtime_report {
            report.ensure_valid().map_err(|_| ControlError::Invalid)?;
        }
        if self.workspace_git_origins.len() > 256
            || self
                .workspace_git_origins
                .iter()
                .any(|origin| gatehouse_wire::workspace_git_origin(origin, true).is_err())
        {
            return Err(ControlError::Invalid);
        }
        if self.shared_storage_roots.len() > 64
            || self
                .shared_storage_roots
                .iter()
                .any(|(id, path)| !is_ascii_id(id) || !is_clean_shared_root(path))
        {
            return Err(ControlError::Invalid);
        }
        if self.acp_agents.len() > gatehouse_wire::MAX_ACP_AGENTS {
            return Err(ControlError::Invalid);
        }
        let mut acp_ids = std::collections::BTreeSet::new();
        for agent in &self.acp_agents {
            agent.ensure_valid().map_err(|_| ControlError::Invalid)?;
            if !acp_ids.insert(agent.id.as_str()) {
                return Err(ControlError::Invalid);
            }
        }
        if !is_ascii_id(&self.orchestrator_id)
            || self.version.is_empty()
            || self.version.len() > 128
            || self.version.contains('\0')
            || self.capacity == 0
            || self.capacity > 10_000
        {
            return Err(ControlError::Invalid);
        }
        Ok(())
    }
}

impl ClientMessage {
    pub fn ensure_valid(&self) -> Result<(), ControlError> {
        match self {
            Self::Editor(event) => event.ensure_valid().map_err(|_| ControlError::Invalid),
            Self::Tunnel(event) => event.ensure_valid().map_err(|_| ControlError::Invalid),
            Self::Terminal(envelope) => envelope.ensure_valid().map_err(|_| ControlError::Invalid),
            Self::Hello {
                heartbeat,
                runtime_epoch,
                ..
            } => {
                runtime_epoch
                    .ensure_valid()
                    .map_err(|_| ControlError::Invalid)?;
                heartbeat.ensure_valid()
            }
            Self::Heartbeat(heartbeat) => heartbeat.ensure_valid(),
            Self::AssignmentResult {
                sequence,
                is_success,
                failure,
            } => {
                if *sequence == 0 || (*is_success && failure.is_some()) {
                    return Err(ControlError::Invalid);
                }
                Ok(())
            }
            Self::FilesystemResult {
                sequence,
                request_id,
                outcome,
            } => {
                if *sequence == 0 {
                    return Err(ControlError::Invalid);
                }
                request_id
                    .ensure_valid()
                    .map_err(|_| ControlError::Invalid)?;
                outcome.ensure_valid()
            }
            Self::TurnCheckpoint {
                sequence,
                envelope,
                workspace,
            } => {
                if *sequence == 0
                    || !workspace.is_bounded()
                    || !matches!(
                        envelope.event,
                        gatehouse_wire::HarnessEvent::TurnCompleted { .. }
                            | gatehouse_wire::HarnessEvent::Ready { .. }
                    )
                {
                    return Err(ControlError::Invalid);
                }
                envelope.ensure_valid().map_err(|_| ControlError::Invalid)
            }
            Self::Event { sequence, envelope } => {
                if *sequence == 0 {
                    return Err(ControlError::Invalid);
                }
                envelope.ensure_valid().map_err(|_| ControlError::Invalid)
            }
            Self::EgressTrafficBatch {
                session_id, events, ..
            } => {
                session_id
                    .ensure_valid()
                    .map_err(|_| ControlError::Invalid)?;
                if events.len() > crate::MAX_EGRESS_TRAFFIC_BATCH {
                    return Err(ControlError::Invalid);
                }
                for event in events {
                    event.ensure_valid().map_err(|_| ControlError::Invalid)?;
                    if event.session_id != *session_id {
                        return Err(ControlError::Invalid);
                    }
                }
                Ok(())
            }
        }
    }
}

fn is_ascii_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}

fn is_clean_shared_root(path: &str) -> bool {
    path.starts_with('/')
        && path.len() <= 4096
        && !path.chars().any(char::is_control)
        && !path.contains('\\')
        && !path.contains("//")
        && path
            .split('/')
            .all(|part| part != "." && part != ".." && part != ".gatehouse-workspaces")
}
