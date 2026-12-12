use serde::{Deserialize, Serialize};

use crate::validation::{MAX_TEXT_BYTES, ValidationBuilder};
use crate::{EnsureValid, RequestId, SessionAction, TurnId, ValidationErrors};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    AllowOnce,
    AllowSession,
    Deny,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HarnessCommand {
    SendMessage {
        turn_id: TurnId,
        text: String,
    },
    SteerMessage {
        turn_id: TurnId,
        text: String,
    },
    SendRichMessage {
        turn_id: TurnId,
        text: String,
        images: Vec<crate::ImageAttachment>,
    },
    SelectModel {
        model: String,
    },
    SelectEffort {
        effort: Option<crate::Effort>,
    },
    SetPlanMode {
        enabled: bool,
    },
    SetApprovalPolicy {
        policy: crate::ApprovalPolicy,
    },
    RespondApproval {
        request_id: RequestId,
        decision: ApprovalDecision,
    },
    RespondNetworkPrompt {
        request_id: RequestId,
        decision: ApprovalDecision,
    },
    RespondUserInput {
        request_id: RequestId,
        value: String,
    },
    Resize {
        columns: u16,
        rows: u16,
    },
    Interrupt,
    Terminate,
}

impl HarnessCommand {
    pub fn action(&self) -> SessionAction {
        match self {
            Self::SendMessage { .. }
            | Self::SteerMessage { .. }
            | Self::SendRichMessage { .. }
            | Self::SelectModel { .. }
            | Self::SelectEffort { .. }
            | Self::SetPlanMode { .. }
            | Self::SetApprovalPolicy { .. }
            | Self::RespondUserInput { .. }
            | Self::Resize { .. } => SessionAction::SendInput,
            Self::RespondApproval { .. } | Self::RespondNetworkPrompt { .. } => {
                SessionAction::RespondApproval
            }
            Self::Interrupt => SessionAction::Interrupt,
            Self::Terminate => SessionAction::Terminate,
        }
    }
}

impl EnsureValid for HarnessCommand {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = ValidationBuilder::default();
        match self {
            Self::SendMessage { turn_id, text } | Self::SteerMessage { turn_id, text } => {
                validation.merge(turn_id.ensure_valid(), "turn_id");
                validation.text(text, "text", MAX_TEXT_BYTES);
            }
            Self::SendRichMessage {
                turn_id,
                text,
                images,
            } => {
                validation.merge(turn_id.ensure_valid(), "turn_id");
                validation.bounded_text(text, "text", crate::MAX_RICH_TEXT_BYTES);
                validation.require(
                    (1..=crate::MAX_ATTACHMENTS).contains(&images.len()),
                    "images",
                    "out_of_range",
                    "one to four images required",
                );
                for image in images {
                    validation.merge(image.ensure_valid(), "images");
                }
                validation.require(
                    serde_json::to_vec(self)
                        .is_ok_and(|bytes| bytes.len() <= crate::MAX_RICH_MESSAGE_BYTES),
                    "message",
                    "too_large",
                    "encoded rich message exceeds delivery limit",
                );
            }
            Self::SelectModel { model } => {
                validation.text(model, "model", 256);
            }
            Self::RespondUserInput { request_id, value } => {
                validation.merge(request_id.ensure_valid(), "request_id");
                validation.text(value, "value", MAX_TEXT_BYTES);
            }
            Self::RespondApproval { request_id, .. }
            | Self::RespondNetworkPrompt { request_id, .. } => {
                validation.merge(request_id.ensure_valid(), "request_id");
            }
            Self::Resize { columns, rows } => {
                validation.require(
                    (1..=1_000).contains(columns),
                    "columns",
                    "out_of_range",
                    "must be between 1 and 1000",
                );
                validation.require(
                    (1..=1_000).contains(rows),
                    "rows",
                    "out_of_range",
                    "must be between 1 and 1000",
                );
            }
            Self::Interrupt
            | Self::Terminate
            | Self::SelectEffort { .. }
            | Self::SetPlanMode { .. }
            | Self::SetApprovalPolicy { .. } => {}
        }
        validation.finish()
    }
}
