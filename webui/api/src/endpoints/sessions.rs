use crate::{
    Accepted, ApiError, Client, FilesystemRecord, Launch, Session, SessionMetadata, UsagePage,
    Versioned,
    request::{after, segment},
};
use gatehouse_wire::{
    CommandEnvelope, EventEnvelope, FilesystemRequest, RequestId, SessionId, StartSessionEnvelope,
};
use serde_json::Value;

impl Client {
    pub async fn messages(
        &self,
        id: SessionId,
        cursor: Option<u64>,
    ) -> Result<crate::MessagePage, ApiError> {
        self.get(&after(
            &format!("/api/v1/sessions/{id}/messages"),
            cursor.map(|value| value.to_string()).as_deref(),
        ))
        .await
    }
    pub async fn session(&self, id: SessionId) -> Result<Versioned<Session>, ApiError> {
        self.get(&format!("/api/v1/sessions/{id}")).await
    }
    pub async fn start(
        &self,
        machine: &str,
        envelope: &StartSessionEnvelope,
    ) -> Result<Accepted, ApiError> {
        self.post(
            &format!("/api/v1/machines/{}/sessions", segment(machine)?),
            envelope,
        )
        .await
    }
    pub async fn start_with_credentials(
        &self,
        machine: &str,
        launch: &Launch,
    ) -> Result<Accepted, ApiError> {
        self.post(
            &format!(
                "/api/v1/machines/{}/sessions-with-credentials",
                segment(machine)?
            ),
            launch,
        )
        .await
    }
    pub async fn events(&self, id: SessionId, after: u64) -> Result<Vec<EventEnvelope>, ApiError> {
        self.get(&format!("/api/v1/sessions/{id}/events?after={after}"))
            .await
    }
    pub async fn command(&self, envelope: &CommandEnvelope) -> Result<Accepted, ApiError> {
        self.post(
            &format!("/api/v1/sessions/{}/commands", envelope.session_id),
            envelope,
        )
        .await
    }
    pub async fn session_metadata(
        &self,
        id: SessionId,
        metadata: &SessionMetadata,
    ) -> Result<Value, ApiError> {
        self.patch(&format!("/api/v1/sessions/{id}/metadata"), metadata)
            .await
    }
    pub async fn filesystem(
        &self,
        request: &FilesystemRequest,
    ) -> Result<FilesystemRecord, ApiError> {
        self.post(
            &format!("/api/v1/sessions/{}/filesystem", request.session_id),
            request,
        )
        .await
    }
    pub async fn filesystem_result(
        &self,
        id: SessionId,
        request: RequestId,
    ) -> Result<FilesystemRecord, ApiError> {
        self.get(&format!("/api/v1/sessions/{id}/filesystem/{request}"))
            .await
    }
    pub async fn filesystem_result_wait(
        &self,
        id: SessionId,
        request: RequestId,
        wait_ms: u64,
    ) -> Result<FilesystemRecord, ApiError> {
        let clamped = wait_ms.min(2_000);
        self.get(&format!(
            "/api/v1/sessions/{id}/filesystem/{request}?wait_ms={clamped}"
        ))
        .await
    }
    pub async fn usage(&self, id: SessionId, cursor: Option<&str>) -> Result<UsagePage, ApiError> {
        self.get(&after(&format!("/api/v1/sessions/{id}/usage"), cursor))
            .await
    }
}
