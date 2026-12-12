use crate::{ApiError, Client, Revision};
use gatehouse_wire::{
    NotificationDestinationInput, NotificationDestinationRecord, NotificationTestResult,
};

impl Client {
    pub async fn notification_destinations(
        &self,
    ) -> Result<Vec<NotificationDestinationRecord>, ApiError> {
        self.get("/api/v1/notification-destinations").await
    }

    pub async fn notification_destination(
        &self,
        id: &str,
    ) -> Result<NotificationDestinationRecord, ApiError> {
        self.get(&format!(
            "/api/v1/notification-destinations/{}",
            crate::request::segment(id)?
        ))
        .await
    }

    pub async fn put_notification_destination(
        &self,
        request: &Revision<NotificationDestinationInput>,
    ) -> Result<NotificationDestinationRecord, ApiError> {
        self.put(
            &format!(
                "/api/v1/notification-destinations/{}",
                crate::request::segment(&request.value.id)?
            ),
            request,
        )
        .await
    }

    pub async fn delete_notification_destination(
        &self,
        id: &str,
        expected_revision: u64,
    ) -> Result<(), ApiError> {
        let _: serde_json::Value = self
            .delete(&format!(
                "/api/v1/notification-destinations/{}?expected_revision={expected_revision}",
                crate::request::segment(id)?
            ))
            .await?;
        Ok(())
    }

    pub async fn test_notification_destination(
        &self,
        id: &str,
    ) -> Result<NotificationTestResult, ApiError> {
        self.request(
            "POST",
            &format!(
                "/api/v1/notification-destinations/{}/test",
                crate::request::segment(id)?
            ),
            None,
            true,
        )
        .await
    }
}
