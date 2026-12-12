//! Lifecycle-safe background thread launch dispatched in `Workbench`'s `ScopeId`.

use std::collections::BTreeMap;

use dioxus::prelude::*;
use gatehouse_webui_api::{ApiError, Client};
use gatehouse_webui_model::DraftAttachment;
use gatehouse_wire::{ActorId, CommandId, RequestId, SessionId, StartSessionEnvelope, TurnId};
use mochiba_webui_component_attachments::{AttachmentHandles, upload_snapshot_for_session};
use mochiba_webui_component_composer_controls::credential_picker::Binding;
use mochiba_webui_component_workspace_picker::LaunchWorkspace;
use mochiba_webui_provider_workbench::{BackgroundLaunches, PendingCommand, WorkerTarget};
use wasm_bindgen::JsCast;

pub(crate) struct BackgroundSubmission {
    pub client: Client,
    pub actor: ActorId,
    pub machine: WorkerTarget,
    pub envelope: StartSessionEnvelope,
    pub workspace: LaunchWorkspace,
    pub credentials: Vec<Binding>,
    pub account: String,
    pub body: String,
    pub attached: Vec<DraftAttachment>,
    pub handles: AttachmentHandles,
}

/// Spawns a snapshot-isolated session launch inside `Workbench`'s scope so navigation never cancels it.
pub(crate) fn dispatch_background_launch(
    launches: BackgroundLaunches,
    submission: BackgroundSubmission,
) {
    let launch_id = RequestId::new();
    let preview = BackgroundLaunches::preview_snippet(&submission.body, submission.attached.len());
    launches.push(launch_id, preview);

    dioxus::dioxus_core::Runtime::current().in_scope(launches.scope, move || {
        spawn(async move {
            let snapshotted_ids: Vec<RequestId> =
                submission.attached.iter().map(|item| item.id).collect();
            let session_id = submission.envelope.request.session_id;
            if let Err(err) = crate::submit::launch(
                &submission.client,
                &submission.machine,
                &submission.envelope,
                &submission.workspace,
                &submission.account,
                &submission.credentials,
            )
            .await
            {
                submission.handles.remove_all(&snapshotted_ids);
                let message = if err == ApiError::Conflict
                    && submission.workspace != LaunchWorkspace::ProfileFolder
                {
                    "This workspace changed or is still in use. Refresh setup, or end its active session before starting another.".into()
                } else {
                    err.to_string()
                };
                launches.mark_failed(launch_id, None, message);
                return;
            }

            let attachment_ids = if submission.attached.is_empty() {
                Vec::new()
            } else {
                match upload_snapshot_for_session(
                    &submission.client,
                    session_id,
                    &submission.attached,
                    &submission.handles,
                )
                .await
                {
                    Ok(ids) => ids,
                    Err(reason) => {
                        launches.mark_failed(launch_id, Some(session_id), reason);
                        return;
                    }
                }
            };

            let pending = PendingCommand {
                text: submission.body,
                images: attachment_ids.clone(),
                command_id: CommandId::new(),
                turn_id: TurnId::new(),
            };
            match crate::send_message::send(
                &submission.client,
                submission.actor,
                session_id,
                &pending,
                &attachment_ids,
            )
            .await
            {
                Ok(()) => launches.mark_ready(launch_id, session_id),
                Err(err) => launches.mark_failed(launch_id, Some(session_id), err.to_string()),
            }
        });
    });
}

/// Clears live new-session draft state, restores composer focus, and starts a background launch.
#[allow(clippy::too_many_arguments)]
pub(crate) fn submit_in_background(
    launches: BackgroundLaunches,
    mut text: Signal<String>,
    mut drafts: Signal<BTreeMap<Option<SessionId>, String>>,
    mut attachments: Signal<Vec<DraftAttachment>>,
    mut attachment_drafts: Signal<BTreeMap<Option<SessionId>, Vec<DraftAttachment>>>,
    mut launch_attempt: Signal<Option<crate::launch::PriorLaunch>>,
    mut error: Signal<String>,
    submission: BackgroundSubmission,
) {
    text.set(String::new());
    drafts.write().remove(&None);
    attachments.set(Vec::new());
    attachment_drafts.write().remove(&None);
    launch_attempt.set(None);
    error.set(String::new());
    focus_composer();
    dispatch_background_launch(launches, submission);
}

/// Restores focus to `#composer-message` immediately after clearing a backgrounded draft.
pub(crate) fn focus_composer() {
    if let Some(el) = web_sys::window()
        .and_then(|window| window.document())
        .and_then(|doc| doc.get_element_by_id("composer-message"))
        .and_then(|el| el.dyn_into::<web_sys::HtmlElement>().ok())
    {
        let _ = el.focus();
    }
}
