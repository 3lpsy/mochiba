//! Manual and autosave execution with typed `FsError::Conflict` handling and recovery banner.

use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{ActorId, SessionId};
use mochiba_webui_provider_workbench::fs::FsError;
use mochiba_webui_provider_workbench::{FileDraftStore, OpenFile};

use super::autosave::{SaveState, should_reschedule_after_save};
use super::recovery::RecoveryBannerState;

#[derive(Clone, Copy)]
pub(super) struct SaveHandles {
    pub draft: Signal<String>,
    pub baseline: Signal<String>,
    pub revision: Signal<String>,
    pub banner: Signal<RecoveryBannerState>,
    pub file_drafts: Signal<FileDraftStore>,
    pub busy: Signal<bool>,
    pub save_state: Signal<SaveState>,
    pub autosave_enabled: Signal<bool>,
    pub draft_generation: Signal<u64>,
}

/// Runs a single-flight save against `expected_version`, pausing autosave on typed conflict.
pub(super) fn trigger_save(
    client: Client,
    actor: ActorId,
    session: SessionId,
    saved_file: OpenFile,
    can_edit: bool,
    onsaved: EventHandler<OpenFile>,
    handles: &SaveHandles,
) {
    let mut handles = *handles;
    if !can_edit || (handles.busy)() {
        return;
    }
    let snapshot_text = (handles.draft)();
    if snapshot_text == (handles.baseline)() {
        return;
    }
    let expected_version = (handles.revision)();
    handles.busy.set(true);
    handles.save_state.set(SaveState::Saving);
    spawn(async move {
        match crate::open::save_workspace_file(
            &client,
            actor,
            session,
            saved_file.path.clone(),
            &snapshot_text,
            expected_version,
        )
        .await
        {
            Ok(entry) => {
                handles.revision.set(entry.version.clone());
                handles.baseline.set(snapshot_text.clone());
                handles.banner.set(RecoveryBannerState::Hidden);
                if handles
                    .file_drafts
                    .write()
                    .remove(session, &saved_file.path)
                {
                    handles.file_drafts.peek().save(actor);
                }
                onsaved.call(OpenFile {
                    path: saved_file.path,
                    text: snapshot_text.clone(),
                    version: entry.version,
                    is_complete: true,
                    is_text: true,
                    size: entry.size,
                    media_kind: saved_file.media_kind,
                    content_url: saved_file.content_url,
                });
                let current_draft = (handles.draft)();
                if should_reschedule_after_save(
                    (handles.autosave_enabled)(),
                    can_edit,
                    &current_draft,
                    &snapshot_text,
                    &SaveState::Saved,
                ) {
                    handles.save_state.set(SaveState::Pending);
                    handles.draft_generation += 1;
                } else {
                    handles.save_state.set(SaveState::Saved);
                }
            }
            Err(FsError::Conflict) => {
                handles
                    .save_state
                    .set(SaveState::Conflict(FsError::Conflict.to_string()));
            }
            Err(err) => {
                handles.save_state.set(SaveState::Error(err.to_string()));
            }
        }
        handles.busy.set(false);
    });
}

/// Target parameters for reloading a workspace file from the runtime.
pub(super) struct ReloadTarget {
    pub client: Client,
    pub actor: ActorId,
    pub session: SessionId,
    pub path: String,
    pub is_write_supported: bool,
}

/// Reloads the file from the runtime, clearing any conflict pause and updating editor state.
pub(super) fn trigger_reload(
    target: ReloadTarget,
    onsaved: EventHandler<OpenFile>,
    mut reload: Signal<bool>,
    handles: &SaveHandles,
) {
    let mut handles = *handles;
    handles.busy.set(true);
    spawn(async move {
        match crate::open::open_workspace_file(
            &target.client,
            target.actor,
            target.session,
            target.path,
            None,
            target.is_write_supported,
        )
        .await
        {
            Ok(doc) => {
                handles.draft.set(doc.file.text.clone());
                handles.baseline.set(doc.file.text.clone());
                handles.revision.set(doc.file.version.clone());
                handles.banner.set(RecoveryBannerState::Hidden);
                if handles
                    .file_drafts
                    .write()
                    .remove(target.session, &doc.file.path)
                {
                    handles.file_drafts.peek().save(target.actor);
                }
                onsaved.call(doc.file);
                reload.set(false);
                handles.save_state.set(SaveState::Idle);
            }
            Err(err) => handles.save_state.set(SaveState::Error(err)),
        }
        handles.busy.set(false);
    });
}

#[component]
pub(super) fn ConflictBanner(
    message: String,
    is_busy: bool,
    on_reload: EventHandler<()>,
    on_dismiss: EventHandler<()>,
) -> Element {
    rsx! {
        div { class: "editor-conflict-banner", role: "alert",
            span { class: "editor-conflict-message",
                strong { "File changed on disk. " }
                "{message} Autosave is paused."
            }
            div { class: "editor-conflict-actions",
                button {
                    r#type: "button",
                    class: "primary",
                    disabled: is_busy,
                    onclick: move |_| on_reload.call(()),
                    "Reload latest"
                }
                button {
                    r#type: "button",
                    disabled: is_busy,
                    onclick: move |_| on_dismiss.call(()),
                    "Dismiss"
                }
            }
        }
    }
}
