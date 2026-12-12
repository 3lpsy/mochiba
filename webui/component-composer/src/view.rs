use crate::attachments::{handle_drop, handle_paste};
use crate::submit_dispatch::{SubmitContext, dispatch_submit};
use crate::view_actions::{ComposerActions, ComposerStatus, use_composer_upload_effect};
use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Principal};
use gatehouse_webui_model::is_attachment_blocking_send;
use gatehouse_wire::SessionId;
use mochiba_webui_component_attachments::AttachmentHandles;
use mochiba_webui_provider_workbench::BackgroundLaunches;

#[component]
#[allow(clippy::too_many_lines)]
pub fn Composer(
    client: Client,
    principal: Principal,
    session: Option<SessionId>,
    session_rows: Signal<Vec<gatehouse_webui_api::Document<gatehouse_webui_api::SessionSummary>>>,
    is_visible: bool,
    is_switching: bool,
    end_status: Option<gatehouse_webui_api::SessionEndStatus>,
    on_started: EventHandler<SessionId>,
) -> Element {
    let pending_commands =
        use_context::<Signal<mochiba_webui_provider_workbench::PendingCommands>>();
    let background_launches = try_use_context::<BackgroundLaunches>();
    let handles = use_context::<AttachmentHandles>();
    let selected_worker = use_signal(|| None::<(gatehouse_wire::ProfileId, String)>);
    let launch_attempt = use_signal(|| None::<crate::launch::PriorLaunch>);
    let crate::launch::LaunchPrefSignals {
        mut account,
        mut runtime_account_explicit,
        model,
        workspace,
        profile_id,
        is_profile_explicit,
        approval_policy,
        mut harness,
        mut acp_agent_id,
    } = crate::launch::use_launch_pref_signals(session);
    let mut account_valid = use_signal(|| false);
    let model_pending = use_signal(|| false);
    let controls = mochiba_webui_component_composer_controls::session_controls::use_controls(
        client.clone(),
        session,
    );
    let catalog_models = use_signal(Vec::<String>::new);
    let credentials = use_signal(
        Vec::<mochiba_webui_component_composer_controls::credential_picker::Binding>::new,
    );
    let mochiba_webui_component_composer_mentions::drafts::Drafts {
        texts_by_session: mut drafts,
        mut text,
        attachments_by_session: attachment_drafts,
        attachments,
    } = mochiba_webui_component_composer_mentions::drafts::use_drafts(session);
    let plan = use_signal(|| false);
    let mut is_drag_over = use_signal(|| false);
    use_composer_upload_effect(
        client.clone(),
        session,
        end_status,
        attachments,
        handles.clone(),
    );
    let busy = use_signal(|| false);
    let error = use_signal(String::new);
    let mut stashes_open = use_signal(|| false);
    let mut stash_notice = use_signal(String::new);
    let mut reconciled = use_signal(|| false);
    let mut reconcile_seq = use_signal(|| 0_u64);
    let reconcile_client = client.clone();
    use_effect(move || {
        let _ = reconcile_seq();
        if let Some(session_id) = session
            && !reconciled()
            && attachments
                .read()
                .iter()
                .any(gatehouse_webui_model::DraftAttachment::is_ready)
        {
            reconciled.set(true);
            let api = reconcile_client.clone();
            spawn(async move {
                mochiba_webui_component_attachments::reconcile_session_attachments(
                    &api,
                    session_id,
                    attachments,
                )
                .await;
            });
        }
    });
    let (conversation_session, resolved_voice_caps) = crate::voice::use_voice_session(
        client.clone(),
        is_visible,
        end_status,
        is_switching,
        session,
    );
    let configuration =
        mochiba_webui_component_composer_controls::launch_configuration::use_launch_configuration(
            client.clone(),
            is_visible,
            profile_id,
            is_profile_explicit,
            harness,
            credentials,
            approval_policy,
        );
    let workspace_catalog = mochiba_webui_component_workspace_picker::use_workspaces(
        client.clone(),
        configuration.revision,
    );
    let worker_templates =
        crate::worker::use_worker_templates(client.clone(), configuration.revision);
    let network_policies =
        crate::worker::use_network_policies(client.clone(), configuration.revision);
    let catalogs = configuration.catalogs;
    // Reconcile harness and ACP agent ID on profile changes and suppress provider accounts for ACP.
    use_effect(move || {
        let current_profile_id = profile_id();
        let current_harness = harness();
        let current_acp = acp_agent_id();
        if let Some(Ok((profiles, _))) = catalogs.read().as_ref()
            && let Some(row) = profiles.iter().find(|row| row.id == current_profile_id)
            && let Some((next_harness, next_acp)) =
                crate::launch::reconcile_agent_selection(&row.value, &current_harness, &current_acp)
        {
            let leaving_acp = current_harness == "acp" && next_harness != "acp";
            if *harness.peek() != next_harness {
                harness.set(next_harness);
            }
            if *acp_agent_id.peek() != next_acp {
                acp_agent_id.set(next_acp);
            }
            if leaving_acp {
                runtime_account_explicit.set(false);
                account_valid.set(false);
            }
            return;
        }
        if current_harness == "acp" {
            if !account.peek().is_empty() {
                account.set(String::new());
            }
            if !*runtime_account_explicit.peek() {
                runtime_account_explicit.set(true);
            }
            if !*account_valid.peek() {
                account_valid.set(true);
            }
        }
    });
    let catalogs_ready = *catalogs.state().read() == UseResourceState::Ready;
    let network_policies_ready = *network_policies.state().read() == UseResourceState::Ready;
    let catalog_revision = configuration.revision;
    let mut hydrated_workspace_checked = use_signal(|| false);
    let mut workspace = workspace;
    use_effect(move || {
        if session.is_none()
            && !*hydrated_workspace_checked.peek()
            && let Some(Ok(choices)) = workspace_catalog.read().as_ref()
        {
            hydrated_workspace_checked.set(true);
            let current = workspace.peek().clone();
            if !current.is_empty()
                && current != "__scratch__"
                && !choices.rows.iter().any(|row| row.value.id == current)
            {
                workspace.set(String::new());
            }
        }
    });
    let mut hydrated_model_checked = use_signal(|| false);
    let mut model = model;
    use_effect(move || {
        if session.is_none() && !*hydrated_model_checked.peek() {
            let models = catalog_models.read();
            if !models.is_empty() {
                hydrated_model_checked.set(true);
                let current = model.peek().clone();
                if !current.is_empty() && !models.contains(&current) {
                    model.set(String::new());
                }
            }
        }
    });
    let actor = principal.actor_id;

    let submit_ctx = SubmitContext {
        client: client.clone(),
        actor,
        session,
        end_status,
        is_switching,
        catalogs,
        network_policies,
        workspace_catalog,
        selected_worker,
        launch_attempt,
        profile_id,
        harness,
        acp_agent_id,
        model,
        plan,
        approval_policy,
        workspace,
        account_valid,
        credentials,
        account,
        model_pending,
        controls,
        text,
        drafts,
        attachments,
        attachment_drafts,
        pending_commands,
        background_launches,
        handles: handles.clone(),
        busy,
        error,
        on_started,
    };
    let keyboard_ctx = submit_ctx.clone();
    let empty_ctx = submit_ctx.clone();

    let runtime_availability =
        crate::launch::runtime_availability(catalogs, worker_templates, &profile_id());
    let selected_profile = crate::launch::selected_profile(catalogs, &profile_id());
    let capability_guidance = selected_profile.as_ref().and_then(|profile| {
        let catalogs_read = catalogs.read();
        let (_, machines) = catalogs_read.as_ref()?.as_ref().ok()?;
        let policies_read = network_policies.read();
        let policy_rows = policies_read
            .as_ref()
            .and_then(|res| res.as_ref().ok())
            .map(Vec::as_slice);
        mochiba_webui_component_composer_controls::session_launch::eligibility_guidance(
            profile,
            machines,
            policy_rows,
        )
    });
    let needs_network_policies = selected_profile.as_ref().is_some_and(|p| {
        matches!(
            p.runtime.network,
            gatehouse_wire::NetworkAccess::Policy { .. }
        )
    });
    let mention_skills =
        crate::launch::mention_skills(session, selected_profile.as_ref(), session_rows, catalogs);
    let policies = crate::launch::approval_policies(selected_profile.as_ref());
    let is_plan = if session.is_some() {
        (controls.is_plan)()
    } else {
        plan()
    };
    let attachments_blocking = is_attachment_blocking_send(&attachments.read());
    let is_send_disabled = end_status.is_some()
        || is_switching
        || busy()
        || attachments_blocking
        || model_pending()
        || controls.pending.read().is_some()
        || (session.is_none()
            && (!account_valid()
                || !catalogs_ready
                || (needs_network_policies && !network_policies_ready)))
        || (text().trim().is_empty() && attachments.read().is_empty());
    let (drop_client, drop_handles) = (client.clone(), handles.clone());
    let (paste_client, paste_handles) = (client.clone(), handles.clone());

    rsx! { section { class: "lower-section workbench-composer",
        style { {mochiba_webui_composer_voice::STYLE} }
        div { class: "composer-inner",
        if let Some(id) = session { mochiba_webui_component_requests::PendingRequests { client: client.clone(), actor: principal.actor_id, session: id } }
        if let Some(status) = end_status { p { class: "control-status", role: "status", {crate::submit::end_status_message(status)} } }
        crate::voice_controls::VoiceConversationSlot {
            client: client.clone(), actor, session, is_visible, is_switching, end_status,
            busy, attachments, model_pending, controls_pending: controls.pending,
            error, conversation_session, capabilities: resolved_voice_caps.clone(),
        }
        fieldset { disabled: end_status.is_some(), style: "border:0;margin:0;padding:0;min-width:0",
        div { class: if is_drag_over() { "composer drop-active" } else { "composer" },
            ondragenter: move |e| { e.prevent_default(); is_drag_over.set(true); },
            ondragover: move |e| { e.prevent_default(); is_drag_over.set(true); },
            ondragleave: move |_| is_drag_over.set(false),
            ondrop: move |e| { is_drag_over.set(false); handle_drop(&e, end_status.is_some() || busy(), &drop_client, session, attachments, &drop_handles, error); },
            onpaste: move |e| handle_paste(&e, end_status.is_some() || busy(), &paste_client, session, attachments, &paste_handles, error),
            if session.is_none() {
                crate::launch_bar::LaunchBar {
                    client: client.clone(), actor_id: principal.actor_id, catalogs, worker_templates, catalogs_ready, catalog_revision, workspace_catalog,
                    selected_profile, profile_id, is_profile_explicit, harness, acp_agent_id, workspace, selected_worker,
                    account, runtime_account_explicit, account_valid,
                    account_profile: (configuration.scope)().map(|(id, _)| id), credentials,
                    catalog_models, model, is_default_unavailable: configuration.is_default_unavailable,
                    runtime_availability, capability_guidance, busy, error, on_open_empty: move |()| dispatch_submit(empty_ctx.clone(), true),
                }
            }
            div { class: "composer-main",
                if is_drag_over() { div { class: "composer-drop-hint", role: "status", "Drop files to attach (up to 100 files, 50 MiB max)" } }
                mochiba_webui_component_attachments::Previews { client: client.clone(), session, items: attachments, handles: handles.clone() }
                mochiba_webui_component_composer_mentions::mentions::ComposerInput { client: client.clone(), actor: principal.actor_id, session, text, attachments,
                    models: catalog_models, threads: session_rows, skills: mention_skills,
                    on_change: move |value: String| { text.set(value.clone()); drafts.write().insert(session, value); stash_notice.set(String::new()); },
                    on_send: move |()| dispatch_submit(keyboard_ctx.clone(), false),
                    on_open_stashes: move |()| stashes_open.set(true),
                }
                ComposerActions {
                    client: client.clone(), principal, session, is_visible, is_switching, end_status,
                    harness, policies, plan, approval_policy, model, catalog_models, model_pending,
                    controls, text, drafts, attachments, handles, error, busy, is_plan,
                    attachments_blocking, is_send_disabled, conversation_session,
                    voice_capabilities: resolved_voice_caps, stashes_open, on_send: move |()| dispatch_submit(submit_ctx.clone(), false),
                }
            }
        }
        }
        if !stash_notice().is_empty() {
            p { class: "control-status", role: "status", "{stash_notice}" }
        }
        if stashes_open() {
            mochiba_webui_component_composer_mentions::StashDrawer {
                session,
                sessions: session_rows,
                text,
                drafts,
                attachments,
                on_reconcile: move |()| {
                    reconciled.set(false);
                    reconcile_seq.set(reconcile_seq().wrapping_add(1));
                },
                on_notice: move |msg: String| stash_notice.set(msg),
                on_close: move |()| stashes_open.set(false),
            }
        }
        ComposerStatus { session, catalog_error: catalogs.read().as_ref().and_then(|res| res.as_ref().err()).map(ToString::to_string), catalog_revision, controls, error }
        }
    } }
}
