use crate::{
    Accepted, ApiError, Client, TerminalInput, TerminalOpen, TerminalOutput, TerminalResize,
};
use gatehouse_wire::{RequestId, SessionId};

impl Client {
    pub async fn list_terminals(&self, session: SessionId) -> Result<Vec<RequestId>, ApiError> {
        self.get(&format!("/api/v1/sessions/{session}/terminals"))
            .await
    }
    pub async fn terminal_open(
        &self,
        session: SessionId,
        request: &TerminalOpen,
    ) -> Result<Accepted, ApiError> {
        self.post(&format!("/api/v1/sessions/{session}/terminals"), request)
            .await
    }
    pub async fn terminal_input(
        &self,
        session: SessionId,
        terminal: RequestId,
        request: &TerminalInput,
    ) -> Result<Accepted, ApiError> {
        self.post(
            &format!("/api/v1/sessions/{session}/terminals/{terminal}/input"),
            request,
        )
        .await
    }
    pub async fn terminal_resize(
        &self,
        session: SessionId,
        terminal: RequestId,
        request: &TerminalResize,
    ) -> Result<Accepted, ApiError> {
        self.post(
            &format!("/api/v1/sessions/{session}/terminals/{terminal}/resize"),
            request,
        )
        .await
    }
    pub async fn terminal_close(
        &self,
        session: SessionId,
        terminal: RequestId,
    ) -> Result<Accepted, ApiError> {
        self.delete(&format!("/api/v1/sessions/{session}/terminals/{terminal}"))
            .await
    }
    pub async fn terminal_output(
        &self,
        session: SessionId,
        terminal: RequestId,
        after: u64,
    ) -> Result<TerminalOutput, ApiError> {
        self.get(&format!(
            "/api/v1/sessions/{session}/terminals/{terminal}?after={after}"
        ))
        .await
    }
}
