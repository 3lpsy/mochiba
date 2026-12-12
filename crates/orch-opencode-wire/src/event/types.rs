use serde_json::Value;

use crate::PermissionRequest;

#[derive(Debug, Clone, PartialEq)]
pub struct OpenCodeEvent {
    pub(crate) id: Option<String>,
    pub(crate) event_type: String,
    pub(crate) data: EventData,
    pub(crate) raw: Value,
}

impl OpenCodeEvent {
    pub fn id(&self) -> Option<&str> {
        self.id.as_deref()
    }

    pub fn event_type(&self) -> &str {
        &self.event_type
    }

    pub fn data(&self) -> &EventData {
        &self.data
    }

    pub fn raw(&self) -> &Value {
        &self.raw
    }

    pub fn session_id(&self) -> Option<&str> {
        match &self.data {
            EventData::PartDelta(value) => Some(&value.session_id),
            EventData::PartUpdated(value) => Some(&value.session_id),
            EventData::Status(value) => Some(&value.session_id),
            EventData::Idle(value) => Some(&value.session_id),
            EventData::Error(value) => value.session_id.as_deref(),
            EventData::Permission(value) => Some(&value.session_id),
            EventData::Question(value) => Some(&value.session_id),
            EventData::Other => self
                .raw
                .get("properties")
                .and_then(|properties| properties.get("sessionID"))
                .and_then(Value::as_str),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum EventData {
    PartDelta(PartDelta),
    PartUpdated(PartUpdate),
    Status(StatusUpdate),
    Idle(SessionMarker),
    Error(SessionError),
    Permission(PermissionRequest),
    Question(QuestionRequest),
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartDelta {
    pub session_id: String,
    pub message_id: String,
    pub part_id: String,
    pub field: String,
    pub delta: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PartUpdate {
    pub session_id: String,
    pub part: ProviderPart,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ProviderPart {
    Text {
        id: String,
    },
    Reasoning {
        id: String,
    },
    Tool {
        id: String,
        call_id: String,
        name: String,
        status: ProviderToolStatus,
    },
    StepFinish {
        id: String,
        input_tokens: u64,
        output_tokens: u64,
        cache_read: Option<u64>,
        cache_write: Option<u64>,
        reasoning: Option<u64>,
    },
    Other {
        id: String,
        kind: String,
    },
}

impl ProviderPart {
    pub fn id(&self) -> &str {
        match self {
            Self::Text { id }
            | Self::Reasoning { id }
            | Self::Tool { id, .. }
            | Self::StepFinish { id, .. }
            | Self::Other { id, .. } => id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderToolStatus {
    Pending { title: Option<String> },
    Running { title: Option<String> },
    Completed { title: String, output: String },
    Error { error: String },
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusUpdate {
    pub session_id: String,
    pub status: ProviderStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderStatus {
    Idle,
    Busy,
    Retry { message: String },
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionMarker {
    pub session_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionError {
    pub session_id: Option<String>,
    pub code: String,
    pub message: String,
    pub is_retryable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionRequest {
    pub id: String,
    pub session_id: String,
    pub prompt: String,
    pub answer_count: usize,
}
