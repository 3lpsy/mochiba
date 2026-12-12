use gatehouse_wire::{RequestId, SessionId, TerminalOperation, TerminalRequest};
use mochiba_state::terminal::Buffer;
use mochiba_terminal::TerminalConnections;
use std::time::{Duration, Instant};

#[tokio::test]
async fn failed_close_queue_keeps_cleanup_owned_until_the_close_can_be_delivered() {
    let (_directory, server, principal, _) = mochiba_testkit::fixture().await;
    let connection = RequestId::new();
    let mut receiver = server.attach_terminals("machine", connection).await;
    let terminal = RequestId::new();
    let session = SessionId::new();
    {
        let mut hub = server.terminals.lock().await;
        let sender = &hub.connections["machine"].1;
        for _ in 0..32 {
            sender.try_send(orch_control::ServerMessage::Drain).unwrap();
        }
        let mut buffer = Buffer::new(
            &TerminalRequest {
                session_id: session,
                terminal_id: terminal,
                request_id: terminal,
                actor_id: principal.actor_id,
                operation: TerminalOperation::Open {
                    columns: 80,
                    rows: 24,
                },
            },
            "machine".into(),
            connection,
        );
        buffer.last_poll = Instant::now().checked_sub(Duration::from_mins(31)).unwrap();
        hub.buffers.insert(terminal, buffer);
    }
    server.expire_terminals("machine", connection).await;
    {
        let hub = server.terminals.lock().await;
        assert!(hub.buffers[&terminal].is_closed);
        assert!(!hub.buffers[&terminal].close_sent);
    }
    for _ in 0..32 {
        receiver.recv().await.unwrap();
    }
    server.expire_terminals("machine", connection).await;
    let orch_control::ServerMessage::Terminal(request) = receiver.recv().await.unwrap() else {
        panic!("expected close")
    };
    assert!(matches!(request.operation, TerminalOperation::Close));
    {
        let hub = server.terminals.lock().await;
        assert_eq!(
            hub.buffers[&terminal].close_request,
            Some(request.request_id)
        );
    }
    server.disconnect_terminals("machine", connection).await;
    server.expire_terminals("machine", connection).await;
    assert!(
        !server
            .terminals
            .lock()
            .await
            .buffers
            .contains_key(&terminal)
    );
}
