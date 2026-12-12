use async_trait::async_trait;
use gatehouse_wire::{HarnessCommand, HarnessEvent, HarnessKind, SessionId};

use crate::DriverError;

#[async_trait]
pub trait HarnessSession: Send + Sync {
    fn harness(&self) -> HarnessKind;

    fn session_id(&self) -> SessionId;

    async fn send(&self, command: HarnessCommand) -> Result<(), DriverError>;

    async fn next_event(&self) -> Result<Option<HarnessEvent>, DriverError>;

    async fn suspend(&self) -> Result<(), DriverError> {
        Err(DriverError::Unsupported {
            harness: self.harness(),
            operation: "session suspension",
        })
    }

    async fn resume(&self) -> Result<(), DriverError> {
        Err(DriverError::Unsupported {
            harness: self.harness(),
            operation: "session resumption",
        })
    }

    async fn ensure_terminated(&self) -> Result<(), DriverError>;
}
