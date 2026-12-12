//! Reactive lifecycle hooks for `FileEditor`: draft sync, line jumps, and debounced autosave.

use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{ActorId, SessionId};
use mochiba_webui_provider_workbench::{FileDraft, FileDraftStore, OpenFile, persistence::now_ms};

use super::autosave::{AUTOSAVE_DEBOUNCE_MS, AutosaveCheck, SaveState, should_trigger_autosave};
use super::body::EditorView;
use super::code_editor::{scroll_editor_to_line, scroll_source_to_line};
use super::save_actions::{SaveHandles, trigger_save};

/// Keeps unsaved text drafts mirrored in the persisted `FileDraftStore` across tab switches and reloads.
#[allow(clippy::too_many_arguments)]
pub(super) fn use_file_draft_sync(
    actor: ActorId,
    session: SessionId,
    path: String,
    is_text: bool,
    can_edit: bool,
    draft: Signal<String>,
    baseline: Signal<String>,
    revision: Signal<String>,
    mut file_drafts: Signal<FileDraftStore>,
) {
    use_effect(move || {
        if !is_text || !can_edit {
            return;
        }
        let current = draft();
        if current == baseline() {
            if file_drafts.write().remove(session, &path) {
                file_drafts.peek().save(actor);
            }
        } else {
            file_drafts.write().upsert(FileDraft {
                session_id: session,
                path: path.clone(),
                base_version: revision(),
                text: current,
                updated_at_ms: now_ms(),
            });
        }
    });
}

/// Switches `Rich` views to `Source` and scrolls the active code surface when a line target arrives.
pub(super) fn use_line_jump(
    target_line: Option<(u32, u64)>,
    mut last_target_nonce: Signal<u64>,
    mut active_target_line: Signal<Option<u32>>,
    mut mode: Signal<EditorView>,
    input_id: Signal<String>,
    source_id: Signal<String>,
) {
    use_effect(use_reactive((&target_line,), move |(incoming,)| {
        let Some((line, nonce)) = incoming else {
            return;
        };
        if nonce == *last_target_nonce.peek() {
            return;
        }
        last_target_nonce.set(nonce);
        active_target_line.set(Some(line));
        if *mode.peek() == EditorView::Rich {
            mode.set(EditorView::Source);
        }
        let target_mode = *mode.peek();
        let edit_id = input_id();
        let view_id = source_id();
        spawn(async move {
            gloo_timers::future::TimeoutFuture::new(20).await;
            if target_mode == EditorView::Edit {
                scroll_editor_to_line(&edit_id, line);
            } else {
                scroll_source_to_line(&view_id, line);
            }
        });
    }));
}

/// Runs the 500 ms debounced autosave worker without re-arming on `Error` or `Idle` transitions.
pub(super) fn use_autosave_worker(
    client: Client,
    actor: ActorId,
    session: SessionId,
    file: OpenFile,
    can_edit: bool,
    onsaved: EventHandler<OpenFile>,
    handles: &SaveHandles,
) {
    let handles = *handles;
    let mut can_edit_sig = use_signal(|| can_edit);
    use_effect(use_reactive((&can_edit,), move |(editable,)| {
        if *can_edit_sig.peek() != editable {
            can_edit_sig.set(editable);
        }
    }));

    use_effect(move || {
        let scheduled = (handles.draft_generation)();
        let enabled = (handles.autosave_enabled)();
        let editable = can_edit_sig();
        // Peek save_state so Error or Conflict-dismiss transitions never trigger a retry storm.
        if !enabled
            || !editable
            || scheduled == 0
            || !matches!(*handles.save_state.peek(), SaveState::Pending)
        {
            return;
        }
        let api = client.clone();
        let file_meta = file.clone();
        spawn(async move {
            gloo_timers::future::TimeoutFuture::new(AUTOSAVE_DEBOUNCE_MS).await;
            let live_can_edit = *can_edit_sig.peek();
            let dirty = handles.draft.peek().as_str() != handles.baseline.peek().as_str();
            if should_trigger_autosave(&AutosaveCheck {
                can_autosave: *handles.autosave_enabled.peek() && live_can_edit,
                is_busy: *handles.busy.peek(),
                is_dirty: dirty,
                state: &handles.save_state.peek(),
                current_generation: *handles.draft_generation.peek(),
                scheduled_generation: scheduled,
            }) {
                trigger_save(
                    api,
                    actor,
                    session,
                    file_meta,
                    live_can_edit,
                    onsaved,
                    &handles,
                );
            }
        });
    });
}
