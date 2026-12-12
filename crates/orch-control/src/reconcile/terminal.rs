use super::ControlLoop;
use gatehouse_wire::{TerminalEnvelope, TerminalEvent, TerminalRequest};
use tokio::{sync::mpsc, task::JoinSet};
impl ControlLoop {
    pub(super) async fn terminal_request(
        &self,
        request: TerminalRequest,
        sender: &mpsc::Sender<TerminalEnvelope>,
        tasks: &mut JoinSet<()>,
    ) -> TerminalEnvelope {
        let session_id = request.session_id;
        let terminal_id = request.terminal_id;
        let request_id = request.request_id;
        let result = self.manager.terminal(request).await;
        if let Err(error) = &result {
            tracing::warn!(%session_id, %terminal_id, %request_id, reason = error.reason(), "terminal request failed");
        }
        let is_success = result.is_ok();
        if let Ok(Some(terminal)) = result {
            let sender = sender.clone();
            tasks.spawn(async move {
                let mut sequence = 0u64;
                while let Ok(Some(bytes)) = terminal.read().await {
                    sequence += 1;
                    let event = TerminalEnvelope {
                        session_id,
                        terminal_id,
                        event: TerminalEvent::Output {
                            sequence,
                            bytes: bytes.to_vec(),
                        },
                    };
                    if !matches!(
                        tokio::time::timeout(std::time::Duration::from_secs(5), sender.send(event))
                            .await,
                        Ok(Ok(()))
                    ) {
                        break;
                    }
                }
                if let Err(error) = terminal.close().await {
                    tracing::warn!(%session_id, %terminal_id, %error, "terminal close failed");
                    return;
                }
                let _ = sender
                    .send(TerminalEnvelope {
                        session_id,
                        terminal_id,
                        event: TerminalEvent::Closed,
                    })
                    .await;
            });
        }
        TerminalEnvelope {
            session_id,
            terminal_id,
            event: TerminalEvent::Acknowledged {
                request_id,
                is_success,
            },
        }
    }
}
