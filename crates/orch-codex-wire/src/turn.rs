use crate::{
    WireError,
    validation::{MAX_ID_BYTES, MAX_TEXT_BYTES, ensure_text},
};
use serde::Serialize;
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum UserInput {
    Text { text: String },
    Image { url: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnStartParams {
    pub thread_id: String,
    pub input: Vec<UserInput>,
    pub client_user_message_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<gatehouse_wire::Effort>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval_policy: Option<crate::ApprovalPolicy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collaboration_mode: Option<CollaborationMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox_policy: Option<SandboxPolicy>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnSteerParams<'a> {
    pub thread_id: &'a str,
    pub expected_turn_id: &'a str,
    pub input: [UserInput; 1],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CollaborationMode {
    mode: &'static str,
    settings: CollaborationSettings,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct CollaborationSettings {
    model: String,
    reasoning_effort: Option<gatehouse_wire::Effort>,
    developer_instructions: Option<String>,
}

impl CollaborationMode {
    pub fn new(is_plan: bool, model: String, effort: Option<gatehouse_wire::Effort>) -> Self {
        Self {
            mode: if is_plan { "plan" } else { "default" },
            settings: CollaborationSettings {
                model,
                reasoning_effort: effort,
                developer_instructions: None,
            },
        }
    }
}

impl TurnStartParams {
    pub fn text(
        thread_id: impl Into<String>,
        client_user_message_id: impl Into<String>,
        text: impl Into<String>,
    ) -> Result<Self, WireError> {
        let value = Self {
            thread_id: thread_id.into(),
            input: vec![UserInput::Text { text: text.into() }],
            client_user_message_id: client_user_message_id.into(),
            model: None,
            effort: None,
            approval_policy: None,
            collaboration_mode: None,
            sandbox_policy: None,
        };
        ensure_text(&value.thread_id, "threadId", MAX_ID_BYTES)?;
        ensure_text(
            &value.client_user_message_id,
            "clientUserMessageId",
            MAX_ID_BYTES,
        )?;
        if let UserInput::Text { text } = &value.input[0] {
            ensure_text(text, "input.text", MAX_TEXT_BYTES)?;
        }
        Ok(value)
    }
    pub fn rich(
        thread_id: &str,
        turn_id: gatehouse_wire::TurnId,
        text: String,
        images: Vec<gatehouse_wire::ImageAttachment>,
    ) -> Result<Self, WireError> {
        use gatehouse_wire::EnsureValid as _;
        gatehouse_wire::HarnessCommand::SendRichMessage {
            turn_id,
            text: text.clone(),
            images: images.clone(),
        }
        .ensure_valid()
        .map_err(|_| WireError::invalid("input", "invalid image message"))?;
        ensure_text(thread_id, "threadId", MAX_ID_BYTES)?;
        let mut input = Vec::new();
        if !text.is_empty() {
            input.push(UserInput::Text { text });
        }
        input.extend(images.into_iter().map(|image| UserInput::Image {
            url: format!("data:{};base64,{}", image.media_type, image.data_base64),
        }));
        Ok(Self {
            thread_id: thread_id.into(),
            client_user_message_id: turn_id.to_string(),
            input,
            model: None,
            effort: None,
            approval_policy: None,
            collaboration_mode: None,
            sandbox_policy: None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnInterruptParams {
    pub thread_id: String,
    pub turn_id: String,
}

impl TurnInterruptParams {
    pub fn new(
        thread_id: impl Into<String>,
        turn_id: impl Into<String>,
    ) -> Result<Self, WireError> {
        let value = Self {
            thread_id: thread_id.into(),
            turn_id: turn_id.into(),
        };
        ensure_text(&value.thread_id, "threadId", MAX_ID_BYTES)?;
        ensure_text(&value.turn_id, "turnId", MAX_ID_BYTES)?;
        Ok(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum SandboxPolicy {
    ReadOnly,
    DangerFullAccess,
    WorkspaceWrite {
        #[serde(rename = "writableRoots")]
        writable_roots: Vec<String>,
        #[serde(rename = "networkAccess")]
        network_access: bool,
    },
}
