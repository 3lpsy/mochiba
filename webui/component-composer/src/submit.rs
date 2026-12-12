use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_webui_model::DraftAttachment;
use gatehouse_wire::{ActorId, RequestId, SessionId, StartSessionEnvelope};
use mochiba_webui_component_attachments::AttachmentHandles;
use std::collections::BTreeMap;

pub(crate) use crate::submit_pre::{PreSubmit, end_status_message, pre_submit};

pub(crate) struct Submission {
    pub client: Client,
    pub actor: ActorId,
    pub session: Option<SessionId>,
    pub launch: Option<(
        mochiba_webui_provider_workbench::WorkerTarget,
        StartSessionEnvelope,
    )>,
    pub workspace: mochiba_webui_component_workspace_picker::LaunchWorkspace,
    pub credentials: Vec<mochiba_webui_component_composer_controls::credential_picker::Binding>,
    pub account: String,
    pub is_empty: bool,
    pub body: String,
    pub attached: Vec<DraftAttachment>,
    pub handles: AttachmentHandles,
    pub on_started: EventHandler<SessionId>,
}

#[derive(Clone, Copy)]
pub(crate) struct SubmissionState {
    pub pending_commands: Signal<mochiba_webui_provider_workbench::PendingCommands>,
    pub drafts: Signal<BTreeMap<Option<SessionId>, String>>,
    pub attachment_drafts: Signal<BTreeMap<Option<SessionId>, Vec<DraftAttachment>>>,
    pub text: Signal<String>,
    pub attachments: Signal<Vec<DraftAttachment>>,
    pub busy: Signal<bool>,
    pub error: Signal<String>,
}

#[allow(clippy::too_many_lines)]
pub(crate) async fn submit(submission: Submission, state: SubmissionState) {
    let SubmissionState {
        mut pending_commands,
        mut drafts,
        mut attachment_drafts,
        mut text,
        mut attachments,
        mut busy,
        mut error,
    } = state;
    let client = submission.client;
    let actor = submission.actor;
    let session = submission.session;
    let is_empty = submission.is_empty;
    let body = submission.body;
    let attached = submission.attached;
    let handles = submission.handles;
    let on_started = submission.on_started;
    let id = match submission.launch {
        Some((machine, envelope)) => match launch(
            &client,
            &machine,
            &envelope,
            &submission.workspace,
            &submission.account,
            &submission.credentials,
        )
        .await
        {
            Ok(_) => envelope.request.session_id,
            Err(e) => {
                error.set(if e == gatehouse_webui_api::ApiError::Conflict
                    && submission.workspace != mochiba_webui_component_workspace_picker::LaunchWorkspace::ProfileFolder
                {
                    "This workspace changed or is still in use. Refresh setup, or end its active session before starting another.".into()
                } else { e.to_string() });
                busy.set(false);
                return;
            }
        },
        None => session.expect("existing session"),
    };
    if !is_empty {
        // Upload any pre-session queued attachments before submitting the first message.
        let attachment_ids: Vec<RequestId> = if attached.is_empty() {
            Vec::new()
        } else {
            match mochiba_webui_component_attachments::upload_all_for_session(
                &client,
                id,
                attachments,
                &handles,
            )
            .await
            {
                Ok(ids) => ids,
                Err(reason) => {
                    error.set(reason);
                    busy.set(false);
                    if session.is_none() {
                        drafts.write().insert(Some(id), text());
                        attachment_drafts.write().insert(Some(id), attachments());
                        drafts.write().remove(&None);
                        attachment_drafts.write().remove(&None);
                        on_started.call(id);
                    }
                    return;
                }
            }
        };

        let pending = pending_commands
            .write()
            .get_or_insert(id, &body, attachment_ids.clone());
        let response =
            crate::send_message::send(&client, actor, id, &pending, &attachment_ids).await;
        match response {
            Ok(()) => {
                pending_commands.write().0.remove(&id);
                let sent_ids: Vec<RequestId> = attached.iter().map(|item| item.id).collect();
                attachments
                    .write()
                    .retain(|item| !sent_ids.contains(&item.id));
                handles.remove_all(&sent_ids);
                if text() == body {
                    text.set(String::new());
                    drafts.write().remove(&session);
                }
            }
            Err(e) => {
                error.set(e.to_string());
                busy.set(false);
                if session.is_none() {
                    drafts.write().insert(Some(id), text());
                    attachment_drafts.write().insert(Some(id), attachments());
                    drafts.write().remove(&None);
                    attachment_drafts.write().remove(&None);
                    on_started.call(id);
                }
                return;
            }
        }
    }
    busy.set(false);
    if session.is_none() {
        drafts.write().insert(Some(id), text());
        attachment_drafts.write().insert(Some(id), attachments());
        drafts.write().remove(&None);
        attachment_drafts.write().remove(&None);
        on_started.call(id);
    }
}

pub(crate) async fn launch(
    client: &Client,
    target: &mochiba_webui_provider_workbench::WorkerTarget,
    envelope: &StartSessionEnvelope,
    workspace: &mochiba_webui_component_workspace_picker::LaunchWorkspace,
    account: &str,
    credentials: &[mochiba_webui_component_composer_controls::credential_picker::Binding],
) -> Result<gatehouse_webui_api::Accepted, gatehouse_webui_api::ApiError> {
    use mochiba_webui_provider_workbench::WorkerTarget;
    if *workspace != mochiba_webui_component_workspace_picker::LaunchWorkspace::ProfileFolder {
        let placement = match target {
            WorkerTarget::Registered(_) => None,
            WorkerTarget::OnDemand(_) => {
                Some(target.ready(client, envelope.request.session_id).await?)
            }
        };
        return crate::workspace_start::start(
            client,
            envelope,
            workspace,
            account,
            credentials,
            placement,
        )
        .await;
    }
    let machine = target.ready(client, envelope.request.session_id).await?;
    if !account.is_empty() {
        client
            .start_with_provider(&machine, envelope, account)
            .await
    } else if credentials.is_empty() {
        client.start(&machine, envelope).await
    } else {
        client
            .start_with_credentials(
                &machine,
                &gatehouse_webui_api::Launch {
                    credentials: credentials
                        .iter()
                        .map(|binding| binding.lease(envelope.request.session_id))
                        .collect(),
                    envelope: envelope.clone(),
                },
            )
            .await
    }
}
