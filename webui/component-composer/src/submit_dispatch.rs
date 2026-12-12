//! Composer submission assembly shared by button click, keyboard submit, and empty launch.

use std::collections::BTreeMap;

use dioxus::prelude::*;
use gatehouse_webui_api::{Client, SessionEndStatus};
use gatehouse_webui_model::{DraftAttachment, is_attachment_blocking_send};
use gatehouse_wire::{ActorId, ApprovalPolicy, ProfileId, SessionId};
use mochiba_webui_component_attachments::AttachmentHandles;
use mochiba_webui_component_composer_controls::credential_picker::Binding;
use mochiba_webui_component_composer_controls::launch_configuration::Catalogs;
use mochiba_webui_component_composer_controls::session_controls::Controls;
use mochiba_webui_component_composer_controls::session_launch::Selection;
use mochiba_webui_component_workspace_picker::{LaunchWorkspace, WorkspaceCatalog};
use mochiba_webui_provider_workbench::{BackgroundLaunches, PendingCommands};

use crate::background::{BackgroundSubmission, submit_in_background};
use crate::launch::{Launch, PriorLaunch};
use crate::submit::{PreSubmit, Submission, SubmissionState, pre_submit, submit};
use crate::worker::NetworkPolicies;

#[derive(Clone)]
pub(crate) struct SubmitContext {
    pub client: Client,
    pub actor: ActorId,
    pub session: Option<SessionId>,
    pub end_status: Option<SessionEndStatus>,
    pub is_switching: bool,
    pub catalogs: Catalogs,
    pub network_policies: NetworkPolicies,
    pub workspace_catalog: WorkspaceCatalog,
    pub selected_worker: Signal<Option<(ProfileId, String)>>,
    pub launch_attempt: Signal<Option<PriorLaunch>>,
    pub profile_id: Signal<String>,
    pub harness: Signal<String>,
    pub acp_agent_id: Signal<String>,
    pub model: Signal<String>,
    pub plan: Signal<bool>,
    pub approval_policy: Signal<Option<ApprovalPolicy>>,
    pub workspace: Signal<String>,
    pub account_valid: Signal<bool>,
    pub credentials: Signal<Vec<Binding>>,
    pub account: Signal<String>,
    pub model_pending: Signal<bool>,
    pub controls: Controls,
    pub text: Signal<String>,
    pub drafts: Signal<BTreeMap<Option<SessionId>, String>>,
    pub attachments: Signal<Vec<DraftAttachment>>,
    pub attachment_drafts: Signal<BTreeMap<Option<SessionId>, Vec<DraftAttachment>>>,
    pub pending_commands: Signal<PendingCommands>,
    pub background_launches: Option<BackgroundLaunches>,
    pub handles: AttachmentHandles,
    pub busy: Signal<bool>,
    pub error: Signal<String>,
    pub on_started: EventHandler<SessionId>,
}

/// Validates launch/message state and dispatches either foreground or background submission.
#[allow(clippy::too_many_lines)]
pub(crate) fn dispatch_submit(mut ctx: SubmitContext, is_empty: bool) {
    if ctx.end_status.is_some()
        || ctx.is_switching
        || (ctx.busy)()
        || is_attachment_blocking_send(&ctx.attachments.read())
        || (ctx.model_pending)()
        || ctx.controls.pending.peek().is_some()
    {
        return;
    }
    let PreSubmit::Continue(body) = pre_submit(
        ctx.session,
        is_empty,
        ctx.text,
        ctx.drafts,
        ctx.attachments,
        ctx.error,
    ) else {
        return;
    };
    let mut new_session = None;
    let mut launch_workspace = LaunchWorkspace::ProfileFolder;
    if ctx.session.is_none() {
        let launch = Launch {
            actor: ctx.actor,
            template: (ctx.selected_worker)()
                .filter(|(id, _)| id.to_string() == (ctx.profile_id)())
                .map(|(_, name)| name),
            selection: Selection {
                profile_id: (ctx.profile_id)(),
                harness: (ctx.harness)(),
                acp_agent_id: ((ctx.harness)() == "acp")
                    .then_some((ctx.acp_agent_id)())
                    .filter(|id| !id.is_empty()),
                workspace: String::new(),
                model: (ctx.model)(),
                is_plan_requested: (ctx.plan)(),
                approval_policy: (ctx.approval_policy)(),
            },
            workspace: &(ctx.workspace)(),
            is_account_valid: (ctx.account_valid)(),
            credentials: &(ctx.credentials)(),
            account: &(ctx.account)(),
        };
        let policy_read = ctx.network_policies.read();
        let policy_rows = policy_read
            .as_ref()
            .and_then(|r| r.as_ref().ok())
            .map(Vec::as_slice);
        match launch.prepare(
            ctx.catalogs,
            policy_rows,
            ctx.workspace_catalog,
            ctx.launch_attempt,
        ) {
            Ok((machine, envelope, workspace)) => {
                new_session = Some((machine, envelope));
                launch_workspace = workspace;
            }
            Err(message) => {
                ctx.error.set(message);
                return;
            }
        }
    }
    if ctx.session.is_none()
        && !is_empty
        && let Some(bg) = ctx
            .background_launches
            .filter(|bg| (bg.is_background_mode)())
        && let Some((machine, envelope)) = new_session
    {
        submit_in_background(
            bg,
            ctx.text,
            ctx.drafts,
            ctx.attachments,
            ctx.attachment_drafts,
            ctx.launch_attempt,
            ctx.error,
            BackgroundSubmission {
                client: ctx.client,
                actor: ctx.actor,
                machine,
                envelope,
                workspace: launch_workspace,
                credentials: (ctx.credentials)(),
                account: (ctx.account)(),
                body,
                attached: (ctx.attachments)(),
                handles: ctx.handles,
            },
        );
        return;
    }
    ctx.busy.set(true);
    ctx.error.set(String::new());
    spawn(submit(
        Submission {
            client: ctx.client,
            actor: ctx.actor,
            session: ctx.session,
            launch: new_session,
            workspace: launch_workspace,
            credentials: (ctx.credentials)(),
            account: (ctx.account)(),
            is_empty,
            body,
            attached: (ctx.attachments)(),
            handles: ctx.handles,
            on_started: ctx.on_started,
        },
        SubmissionState {
            pending_commands: ctx.pending_commands,
            drafts: ctx.drafts,
            attachment_drafts: ctx.attachment_drafts,
            text: ctx.text,
            attachments: ctx.attachments,
            busy: ctx.busy,
            error: ctx.error,
        },
    ));
}
