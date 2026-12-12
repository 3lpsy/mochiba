use super::fixture::receive;
use orch_control::{ControlConnection, ServerMessage};
pub async fn expect_ack(connection: &mut dyn ControlConnection, expected: u64) {
    assert!(
        matches!(receive(connection).await.unwrap(),Some(ServerMessage::AcknowledgeEvents{through_sequence}) if through_sequence==expected)
    );
}

pub async fn report_success(connection: &mut dyn ControlConnection, sequence: u64) {
    connection
        .send(orch_control::ClientMessage::AssignmentResult {
            sequence,
            is_success: true,
            failure: None,
        })
        .await
        .unwrap();
}
