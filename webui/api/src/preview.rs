use gatehouse_wire::{
    CreatePreviewRequest, EnsureValid, PreviewTunnel, PreviewTunnelList, RequestId, SessionId,
};

use crate::{ApiError, Client};

impl Client {
    /// Lists active browser previews and availability for a session.
    pub async fn list_previews(&self, session: SessionId) -> Result<PreviewTunnelList, ApiError> {
        self.get(&format!("/api/v1/sessions/{session}/preview"))
            .await
    }

    /// Creates or refreshes an authenticated browser preview for a session loopback port.
    pub async fn create_preview(
        &self,
        session: SessionId,
        request: &CreatePreviewRequest,
    ) -> Result<PreviewTunnel, ApiError> {
        request.ensure_valid().map_err(|_| ApiError::Invalid)?;
        self.post(&format!("/api/v1/sessions/{session}/preview"), request)
            .await
    }

    /// Revokes an active browser preview lease for a session.
    pub async fn delete_preview(
        &self,
        session: SessionId,
        preview_id: RequestId,
    ) -> Result<(), ApiError> {
        self.delete(&format!("/api/v1/sessions/{session}/preview/{preview_id}"))
            .await
    }
}
