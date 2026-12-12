use super::Buffer;
use crate::ServerError;
use gatehouse_wire::{RequestId, SessionId};
use std::collections::BTreeMap;
use tokio::sync::mpsc;

#[derive(Default)]
pub struct TerminalHub {
    pub connections: BTreeMap<String, (RequestId, mpsc::Sender<orch_control::ServerMessage>)>,
    pub buffers: BTreeMap<RequestId, Buffer>,
}
const HUB_TERMINALS: usize = 256;
const HUB_BYTES: usize = 64 * 1024 * 1024;
impl TerminalHub {
    pub fn ensure_room(&mut self, session: SessionId) -> Result<(), ServerError> {
        if self
            .buffers
            .values()
            .filter(|b| b.session_id == session && b.is_interactive())
            .count()
            >= gatehouse_wire::TERMINALS_PER_SESSION
        {
            return Err(ServerError::Conflict);
        }
        if self.buffers.len() == HUB_TERMINALS {
            let oldest = self
                .buffers
                .iter()
                .filter(|(_, b)| {
                    b.is_reclaimable(self.connections.get(&b.machine).map(|(id, _)| *id))
                })
                .min_by_key(|(_, b)| b.last_poll)
                .map(|(id, _)| *id)
                .ok_or(ServerError::Conflict)?;
            self.buffers.remove(&oldest);
        }
        Ok(())
    }
    pub fn trim_history(&mut self) {
        let mut total: usize = self
            .buffers
            .values()
            .map(|b| b.history.retained_bytes())
            .sum();
        while total > HUB_BYTES {
            let Some(oldest) = self
                .buffers
                .values_mut()
                .filter(|b| b.history.retained_bytes() > 0)
                .min_by_key(|b| b.last_poll)
            else {
                break;
            };
            let previous = oldest.history.retained_bytes();
            oldest.history.discard_oldest();
            total -= previous - oldest.history.retained_bytes();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gatehouse_wire::{TerminalOperation, TerminalRequest};
    use std::time::{Duration, Instant};

    #[test]
    fn full_hub_evicts_the_oldest_finished_shell_without_losing_worker_cleanup() {
        let mut hub = TerminalHub::default();
        let connection = RequestId::new();
        let (sender, _receiver) = mpsc::channel(1);
        hub.connections
            .insert("machine".into(), (connection, sender));
        let mut ids = Vec::new();
        for _ in 0..HUB_TERMINALS {
            let id = RequestId::new();
            let request = TerminalRequest {
                session_id: SessionId::new(),
                actor_id: gatehouse_wire::ActorId::new(),
                terminal_id: id,
                request_id: id,
                operation: TerminalOperation::Open {
                    columns: 80,
                    rows: 24,
                },
            };
            hub.buffers
                .insert(id, Buffer::new(&request, "machine".into(), connection));
            ids.push(id);
        }
        let session = SessionId::new();
        assert!(matches!(
            hub.ensure_room(session),
            Err(ServerError::Conflict)
        ));
        for (index, id) in ids[..3].iter().enumerate() {
            let buffer = hub.buffers.get_mut(id).unwrap();
            buffer.last_poll = Instant::now()
                .checked_sub(Duration::from_secs(60 - index as u64 * 10))
                .unwrap();
            buffer.is_closed = true;
            buffer.close_sent = true;
            if index == 0 {
                buffer.close_request = Some(RequestId::new());
            } else {
                buffer.close_confirmed = true;
            }
        }
        hub.ensure_room(session).unwrap();
        assert!(hub.buffers.contains_key(&ids[0]));
        assert!(!hub.buffers.contains_key(&ids[1]));
        assert!(hub.buffers.contains_key(&ids[2]));
    }
}
