use std::time::{Duration, Instant};

use orch_driver::DriverError;
use orch_opencode_wire::{
    CreateSessionRequest, HealthResponse, MAX_HTTP_BODY_BYTES, MAX_SCHEMA_BODY_BYTES,
    OpenApiDocument, PermissionReply, PromptRequest, ProviderSession, QuestionReply,
    SessionStatusSnapshot,
};
use reqwest::{Method, StatusCode};
use semver::Version;
use url::Url;

use super::{OpenCodeHttp, SseStream};
use crate::error;

impl OpenCodeHttp {
    pub(crate) async fn await_ready(
        &self,
        startup_timeout: Duration,
    ) -> Result<String, DriverError> {
        let deadline = Instant::now() + startup_timeout;
        let mut last_error = None;
        let version = loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                if let Some(error) = last_error {
                    tracing::warn!(%error, "OpenCode health did not become ready before the startup deadline");
                }
                return Err(error::request_timeout("health readiness"));
            }
            match tokio::time::timeout(remaining, self.health()).await {
                Ok(Ok(version)) => break version,
                Ok(Err(error)) => {
                    last_error = Some(error);
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                Err(_) => return Err(error::request_timeout("health readiness")),
            }
        };
        let remaining = deadline.saturating_duration_since(Instant::now());
        tokio::time::timeout(remaining, self.ensure_schema())
            .await
            .map_err(|_| error::request_timeout("OpenAPI schema readiness"))??;
        Ok(version)
    }

    async fn health(&self) -> Result<String, DriverError> {
        let url = self.url(&["global", "health"])?;
        let request = self.request(Method::GET, url);
        let body = self
            .bounded(request, &[StatusCode::OK], 65_536, "health")
            .await?;
        let health = HealthResponse::decode(&body).map_err(error::wire)?;
        Version::parse(&health.version)
            .map_err(|_| error::protocol("OpenCode health returned an invalid semantic version"))?;
        Ok(health.version)
    }

    async fn ensure_schema(&self) -> Result<(), DriverError> {
        let url = self.url(&["doc"])?;
        let request = self.request(Method::GET, url);
        let body = self
            .bounded(
                request,
                &[StatusCode::OK],
                MAX_SCHEMA_BODY_BYTES,
                "OpenAPI schema",
            )
            .await?;
        let schema = OpenApiDocument::decode(&body).map_err(error::wire)?;
        self.is_permission_update_supported.store(
            schema.is_permission_update_supported(),
            std::sync::atomic::Ordering::SeqCst,
        );
        Ok(())
    }

    pub(crate) async fn create_session(
        &self,
        directory: &str,
        request: &CreateSessionRequest,
    ) -> Result<ProviderSession, DriverError> {
        let url = with_directory(self.url(&["session"])?, directory);
        let request = self.request(Method::POST, url).json(request);
        let body = self
            .bounded(
                request,
                &[StatusCode::OK],
                MAX_HTTP_BODY_BYTES,
                "session create",
            )
            .await?;
        ProviderSession::decode(&body).map_err(error::wire)
    }

    pub(crate) async fn get_session(
        &self,
        directory: &str,
        session_id: &str,
    ) -> Result<ProviderSession, DriverError> {
        ProviderSession::ensure_id(session_id).map_err(error::wire)?;
        let url = with_directory(self.url(&["session", session_id])?, directory);
        let request = self.request(Method::GET, url);
        let body = self
            .bounded(
                request,
                &[StatusCode::OK],
                MAX_HTTP_BODY_BYTES,
                "session lookup",
            )
            .await?;
        ProviderSession::decode(&body).map_err(error::wire)
    }

    pub(crate) async fn statuses(
        &self,
        directory: &str,
    ) -> Result<SessionStatusSnapshot, DriverError> {
        let url = with_directory(self.url(&["session", "status"])?, directory);
        let request = self.request(Method::GET, url);
        let body = self
            .bounded(
                request,
                &[StatusCode::OK],
                MAX_HTTP_BODY_BYTES,
                "session status",
            )
            .await?;
        SessionStatusSnapshot::decode(&body).map_err(error::wire)
    }

    pub(crate) async fn prompt(
        &self,
        directory: &str,
        session_id: &str,
        text: &str,
        mut prompt: PromptRequest,
        images: &[gatehouse_wire::ImageAttachment],
    ) -> Result<(), DriverError> {
        if !text.is_empty() {
            prompt
                .parts
                .push(orch_opencode_wire::PromptPart::Text { text: text.into() });
        }
        prompt.parts.extend(
            images
                .iter()
                .map(|image| orch_opencode_wire::PromptPart::File {
                    mime: image.media_type.clone(),
                    url: format!("data:{};base64,{}", image.media_type, image.data_base64),
                }),
        );
        prompt.ensure_valid().map_err(error::wire)?;
        let url = with_directory(
            self.url(&["session", session_id, "prompt_async"])?,
            directory,
        );
        let request = self.request(Method::POST, url).json(&prompt);
        self.empty(request, &[StatusCode::NO_CONTENT], "prompt")
            .await
    }

    pub(crate) async fn abort(&self, directory: &str, session_id: &str) -> Result<(), DriverError> {
        let url = with_directory(self.url(&["session", session_id, "abort"])?, directory);
        let request = self.request(Method::POST, url);
        let body = self
            .bounded(request, &[StatusCode::OK], 64, "abort")
            .await?;
        ensure_boolean(&body, "abort").map(|_| ())
    }

    pub(crate) async fn reply_permission(
        &self,
        directory: &str,
        request_id: &str,
        reply: &PermissionReply,
    ) -> Result<(), DriverError> {
        let url = with_directory(self.url(&["permission", request_id, "reply"])?, directory);
        let request = self.request(Method::POST, url).json(reply);
        let body = self
            .bounded(request, &[StatusCode::OK], 64, "permission reply")
            .await?;
        ensure_true(&body, "permission reply")
    }

    pub(crate) async fn reply_question(
        &self,
        directory: &str,
        request_id: &str,
        reply: &QuestionReply,
    ) -> Result<(), DriverError> {
        let url = with_directory(self.url(&["question", request_id, "reply"])?, directory);
        let request = self.request(Method::POST, url).json(reply);
        let body = self
            .bounded(request, &[StatusCode::OK], 64, "question reply")
            .await?;
        ensure_true(&body, "question reply")
    }

    pub(crate) async fn subscribe(&self, directory: &str) -> Result<SseStream, DriverError> {
        let url = with_directory(self.url(&["event"])?, directory);
        let request = self.request(Method::GET, url);
        let response = self.response(request, "event stream").await?;
        if response.status() != StatusCode::OK {
            return Err(error::protocol(format!(
                "OpenCode event stream returned HTTP {}",
                response.status().as_u16()
            )));
        }
        SseStream::from_response(response)
    }
}

fn with_directory(mut url: Url, directory: &str) -> Url {
    url.query_pairs_mut().append_pair("directory", directory);
    url
}

fn ensure_true(body: &[u8], operation: &'static str) -> Result<(), DriverError> {
    match ensure_boolean(body, operation) {
        Ok(true) => Ok(()),
        _ => Err(error::protocol(format!(
            "OpenCode {operation} returned an invalid acknowledgement"
        ))),
    }
}

fn ensure_boolean(body: &[u8], operation: &'static str) -> Result<bool, DriverError> {
    serde_json::from_slice(body).map_err(|_| {
        error::protocol(format!(
            "OpenCode {operation} returned an invalid acknowledgement"
        ))
    })
}
