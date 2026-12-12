//! Pre-submit validation, `/goal` command interception, and ended-session status copy.

use dioxus::prelude::*;
use gatehouse_webui_model::{DraftAttachment, is_attachment_blocking_send};
use gatehouse_wire::SessionId;
use std::collections::BTreeMap;

/// Returns the user-facing notice for an ending or ended session.
pub(crate) fn end_status_message(status: gatehouse_webui_api::SessionEndStatus) -> &'static str {
    match status {
        gatehouse_webui_api::SessionEndStatus::Ending => {
            "This session is ending. Files and history will be kept."
        }
        gatehouse_webui_api::SessionEndStatus::Ended => {
            "Session ended. Start a new session to continue in this workspace."
        }
        gatehouse_webui_api::SessionEndStatus::RetryRequired => {
            "Session shutdown needs attention. Open Session options to retry cleanup."
        }
    }
}

pub(crate) enum PreSubmit {
    Stop,
    Continue(String),
}

/// Handles `/goal` commands and validates text and attachment readiness before sending.
pub(crate) fn pre_submit(
    session: Option<SessionId>,
    is_empty: bool,
    mut text: Signal<String>,
    mut drafts: Signal<BTreeMap<Option<SessionId>, String>>,
    attachments: Signal<Vec<DraftAttachment>>,
    mut error: Signal<String>,
) -> PreSubmit {
    let body = text();
    if !is_empty
        && let Some(objective) =
            mochiba_webui_component_composer_mentions::mentions::goal_objective(&body)
    {
        if session.is_none() {
            error.set("Open a session to set a goal. Your draft is saved.".into());
        } else if let Err(reason) =
            mochiba_webui_component_composer_mentions::mentions::open_goal(objective)
        {
            error.set(reason.into());
        } else {
            text.set(String::new());
            drafts.write().remove(&session);
            error.set(String::new());
        }
        return PreSubmit::Stop;
    }
    if !is_empty && body.trim().is_empty() && attachments.read().is_empty() {
        return PreSubmit::Stop;
    }
    if !is_empty && is_attachment_blocking_send(&attachments.read()) {
        error.set(
            "Wait for attachments to finish uploading or retry failed uploads before sending."
                .into(),
        );
        return PreSubmit::Stop;
    }
    if !is_empty && body.len() > 1_048_576 {
        error.set("This message exceeds the text limit.".into());
        return PreSubmit::Stop;
    }
    PreSubmit::Continue(body)
}
