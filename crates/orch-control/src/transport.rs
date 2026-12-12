use async_trait::async_trait;

use crate::{ClientMessage, ControlError, ServerMessage};

#[async_trait]
pub trait ControlConnection: Send {
    fn generation(&self) -> u64 {
        0
    }
    async fn send(&mut self, message: ClientMessage) -> Result<(), ControlError>;
    async fn receive(&mut self) -> Result<Option<ServerMessage>, ControlError>;
}

#[async_trait]
pub trait ControlConnector: Send + Sync {
    fn generation(&self) -> u64 {
        0
    }
    async fn connect(
        &self,
        hello: ClientMessage,
    ) -> Result<Box<dyn ControlConnection>, ControlError>;
}
