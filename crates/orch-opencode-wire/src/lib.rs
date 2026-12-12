//! Bounded `OpenCode` HTTP and SSE wire contracts.

mod agent;
mod error;
mod event;
mod health;
mod limits;
mod permission;
mod prompt;
mod question;
mod schema;
mod session;
mod status;
mod validation;

pub use agent::Agent;
pub use error::OpenCodeWireError;
pub use event::{
    EventData, OpenCodeEvent, PartDelta, PartUpdate, ProviderPart, ProviderStatus,
    ProviderToolStatus, QuestionRequest, SessionError, SessionMarker, StatusUpdate,
};
pub use health::HealthResponse;
pub use limits::{
    MAX_HTTP_BODY_BYTES, MAX_SCHEMA_BODY_BYTES, MAX_SSE_BUFFER_BYTES, MAX_SSE_EVENT_BYTES,
};
pub use permission::{PermissionReply, PermissionRequest, PermissionResponse};
pub use prompt::{ModelRef, PromptAgent, PromptPart, PromptRequest};
pub use question::QuestionReply;
pub use schema::OpenApiDocument;
pub use session::{CreateSessionRequest, ProviderSession};
pub use status::SessionStatusSnapshot;

#[cfg(test)]
mod tests;
