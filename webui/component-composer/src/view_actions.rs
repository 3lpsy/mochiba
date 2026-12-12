//! Composer action bar: attachment picker, controls popover, model/stop/voice controls, and send button.

use crate::attachments::AttachFiles;
use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Principal};
use gatehouse_webui_model::DraftAttachment;
use gatehouse_wire::{ApprovalPolicy, SessionId, VoiceCapabilities};
use mochiba_webui_component_attachments::{AttachmentHandles, pump_uploads};
use mochiba_webui_component_composer_controls::session_controls::Controls;
use mochiba_webui_component_icons::{Glyph, Icon};
use std::collections::BTreeMap;

pub(crate) fn use_composer_upload_effect(
    client: Client,
    session: Option<SessionId>,
    end_status: Option<gatehouse_webui_api::SessionEndStatus>,
    attachments: Signal<Vec<DraftAttachment>>,
    handles: AttachmentHandles,
) {
    use_effect(move || {
        if let Some(session_id) = session
            && end_status.is_none()
            && attachments.read().iter().any(DraftAttachment::is_queued)
        {
            pump_uploads(&client, session_id, attachments, &handles);
        }
    });
}

#[component]
#[allow(clippy::too_many_arguments)]
pub(crate) fn ComposerActions(
    client: Client,
    principal: Principal,
    session: Option<SessionId>,
    is_visible: bool,
    is_switching: bool,
    end_status: Option<gatehouse_webui_api::SessionEndStatus>,
    harness: Signal<String>,
    policies: Vec<ApprovalPolicy>,
    plan: Signal<bool>,
    approval_policy: Signal<Option<ApprovalPolicy>>,
    model: Signal<String>,
    catalog_models: Signal<Vec<String>>,
    model_pending: Signal<bool>,
    controls: Controls,
    mut text: Signal<String>,
    mut drafts: Signal<BTreeMap<Option<SessionId>, String>>,
    attachments: Signal<Vec<DraftAttachment>>,
    handles: AttachmentHandles,
    error: Signal<String>,
    busy: Signal<bool>,
    is_plan: bool,
    attachments_blocking: bool,
    is_send_disabled: bool,
    conversation_session: Signal<Option<SessionId>>,
    voice_capabilities: Option<VoiceCapabilities>,
    mut stashes_open: Signal<bool>,
    on_send: EventHandler<()>,
) -> Element {
    let stash = use_context::<Signal<mochiba_webui_component_composer_mentions::Stash>>();
    let stash_count = stash.read().len();
    rsx! {
        div { class: "composer-actions",
            AttachFiles { client: client.clone(), session, attachments, handles, error, busy }
            button {
                class: "composer-stash-trigger",
                r#type: "button",
                title: "Manage saved stashes (/stashes)",
                aria_label: "Stashes ({stash_count})",
                aria_expanded: stashes_open(),
                aria_controls: "stash-manager-drawer",
                onclick: move |_| stashes_open.toggle(),
                Icon { kind: Glyph::Archive, size: 15 }
                if stash_count > 0 {
                    span { "Stashes ({stash_count})" }
                } else {
                    span { "Stashes" }
                }
            }
            button {
                class: "composer-controls-trigger",
                r#type: "button",
                title: if is_plan { "Composer controls · Plan mode on" } else { "Composer controls" },
                aria_label: "Composer controls",
                "popovertarget": "composer-controls",
                Icon { kind: Glyph::Sliders }
                if is_plan { span { "Plan" } }
            }
            div { id: "composer-controls", class: "shell-popover composer-controls", "popover": "auto",
                mochiba_webui_component_composer_controls::composer_options::ComposerOptions {
                    client: client.clone(),
                    actor: principal.actor_id,
                    session,
                    harness: harness(),
                    policies,
                    plan,
                    selected: approval_policy,
                    model: model(),
                    state: controls,
                }
                if let Some(id) = session {
                    mochiba_webui_component_agent_switch::SwitchAgent {
                        client: client.clone(),
                        session: id,
                        is_busy: is_switching
                            || busy()
                            || (controls.is_active)()
                            || controls.pending.read().is_some(),
                    }
                }
                if let Some(id) = session && end_status.is_none() {
                    mochiba_webui_followups::Followups {
                        key: "{id}",
                        client: client.clone(),
                        actor: principal.actor_id,
                        session: id,
                        draft: text,
                        has_attachments: !attachments.read().is_empty(),
                        steer_turn: if (controls.is_steering_supported)() && (controls.is_active)() {
                            (controls.active_turn)()
                        } else {
                            None
                        },
                        on_sent: move |old: String| {
                            if text() == old {
                                text.set(String::new());
                                drafts.write().remove(&session);
                            }
                        },
                    }
                }
            }
            mochiba_webui_component_composer_controls::model_control::ModelControl {
                key: "{session:?}",
                client: client.clone(),
                actor: principal.actor_id,
                session,
                model,
                catalog_models,
                is_pending: model_pending,
            }
            if let Some(id) = session {
                mochiba_webui_component_composer_controls::stop_control::StopControl {
                    client: client.clone(),
                    actor: principal.actor_id,
                    session: id,
                    state: controls,
                }
            }
            crate::voice_controls::VoiceActions {
                client: client.clone(),
                actor: principal.actor_id,
                session,
                is_visible,
                is_switching,
                end_status,
                busy,
                attachments,
                model_pending,
                controls_pending: controls.pending,
                text,
                drafts,
                error,
                conversation_session,
                capabilities: voice_capabilities,
            }
            if session.is_none()
                && let Some(mut bg) = try_use_context::<mochiba_webui_provider_workbench::BackgroundLaunches>()
            {
                button {
                    r#type: "button",
                    class: if (bg.is_background_mode)() { "composer-bg-toggle active" } else { "composer-bg-toggle" },
                    aria_pressed: (bg.is_background_mode)(),
                    title: "Start new thread in background and keep composer ready",
                    onclick: move |_| bg.is_background_mode.toggle(),
                    "Background"
                }
            }
            button {
                class: "primary send",
                aria_label: if busy() {
                    "Sending message"
                } else if attachments_blocking {
                    "Waiting for uploads"
                } else {
                    "Send message"
                },
                title: "Send message · Ctrl / ⌘ Enter",
                disabled: is_send_disabled,
                onclick: move |_| on_send.call(()),
                if busy() {
                    span { class: "sending-indicator", aria_hidden: true, "…" }
                } else {
                    span { class: "visually-hidden", "Send " }
                    span { aria_hidden: true, "↑" }
                }
            }
        }
    }
}

#[component]
pub(crate) fn ComposerStatus(
    session: Option<SessionId>,
    catalog_error: Option<String>,
    mut catalog_revision: Signal<u32>,
    controls: Controls,
    mut error: Signal<String>,
) -> Element {
    rsx! {
        if let Some(e) = catalog_error {
            if session.is_none() {
                p { class: "error", role: "alert", "Could not load session configuration: {e}" }
                button {
                    onclick: move |_| {
                        error.set(String::new());
                        catalog_revision += 1;
                    },
                    "Retry configuration"
                }
            }
        }
        if controls.pending.read().is_some() {
            p { class: "control-status", role: "status", "Waiting for the agent to confirm…" }
        }
        if !(controls.error)().is_empty() {
            p { class: "error", role: "alert", "{controls.error}" }
        }
        if !error().is_empty() {
            p { class: "error", role: "alert", "{error}" }
        }
    }
}
