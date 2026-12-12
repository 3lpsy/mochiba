//! Workspace file editor chrome: header, mode switcher, recovery, autosave, line jumps, and workflows.

use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{ActorId, SessionId};
use mochiba_webui_component_media::{MediaKind, language_for_filename, with_download_param};
use mochiba_webui_provider_workbench::{FileDraftStore, OpenFile};

use super::autosave::{SaveState, load_autosave_enabled, save_autosave_enabled};
use super::body::{DiscardConfirm, EditorBody, EditorView, ReloadConfirm, selection_context};
use super::header::EditorHeader;
use super::hooks::{use_autosave_worker, use_file_draft_sync, use_line_jump};
use super::line_note::LineNotePanel;
use super::recovery::{
    CopyStatus, InitialEditorState, RecoveryBanner, RecoveryBannerState, initial_editor_state,
};
use super::save_actions::{
    ConflictBanner, ReloadTarget, SaveHandles, trigger_reload, trigger_save,
};

#[component]
#[allow(clippy::too_many_lines)]
pub(crate) fn FileEditor(
    client: Client,
    actor: ActorId,
    session: SessionId,
    file: OpenFile,
    is_write_supported: bool,
    #[props(default)] target_line: Option<(u32, u64)>,
    onclose: EventHandler<()>,
    onsaved: EventHandler<OpenFile>,
    oncontext: EventHandler<String>,
) -> Element {
    let mut file_drafts = use_context::<Signal<FileDraftStore>>();
    let can_edit = is_write_supported && file.is_text && file.is_complete;
    let has_rich_mode = file.is_text
        && matches!(
            file.media_kind,
            MediaKind::Markdown | MediaKind::Html | MediaKind::Json | MediaKind::Csv
        );

    // Compute recovery once on mount so keystroke re-renders never clone drafts or mutate context.
    let init = use_hook(|| {
        let store = file_drafts.peek();
        let saved = store.get(session, &file.path);
        let InitialEditorState {
            text,
            version,
            banner,
            open_in_edit,
            should_prune_identical,
        } = initial_editor_state(saved, &file, can_edit);
        let default_mode = if open_in_edit {
            EditorView::Edit
        } else if has_rich_mode {
            EditorView::Rich
        } else {
            EditorView::Source
        };
        (
            Signal::new(text),
            Signal::new(file.text.clone()),
            Signal::new(version),
            Signal::new(banner),
            Signal::new(default_mode),
            std::cell::Cell::new(should_prune_identical),
        )
    });
    let (mut draft, baseline, mut revision, mut banner, mode, prune_once) = init;

    let prune_path = file.path.clone();
    use_effect(move || {
        if prune_once.replace(false) && file_drafts.write().remove(session, &prune_path) {
            file_drafts.peek().save(actor);
        }
    });

    let disk_version = file.version.clone();
    let busy = use_signal(|| false);
    let mut discard = use_signal(|| false);
    let mut reload = use_signal(|| false);
    let mut save_state = use_signal(SaveState::default);
    let mut autosave_enabled = use_signal(move || load_autosave_enabled(actor));
    let mut draft_generation = use_signal(|| 0_u64);
    let mut comment_line = use_signal(|| None::<u32>);
    let active_target_line = use_signal(|| None::<u32>);
    let last_target_nonce = use_signal(|| 0_u64);

    let input_id = use_signal(|| format!("editor-{}", gatehouse_wire::RequestId::new()));
    let source_id = use_signal(|| format!("source-{}", gatehouse_wire::RequestId::new()));
    let is_dirty = file.is_text && can_edit && draft() != baseline();

    let save_handles = SaveHandles {
        draft,
        baseline,
        revision,
        banner,
        file_drafts,
        busy,
        save_state,
        autosave_enabled,
        draft_generation,
    };

    use_file_draft_sync(
        actor,
        session,
        file.path.clone(),
        file.is_text,
        can_edit,
        draft,
        baseline,
        revision,
        file_drafts,
    );
    let _guard = use_hook(move || {
        std::rc::Rc::new(mochiba_webui_provider_workbench::UnloadGuard::new(
            draft, baseline,
        ))
    });
    use_line_jump(
        target_line,
        last_target_nonce,
        active_target_line,
        mode,
        input_id,
        source_id,
    );
    use_autosave_worker(
        client.clone(),
        actor,
        session,
        file.clone(),
        can_edit,
        onsaved,
        &save_handles,
    );

    let reload_now = {
        let reload_client = client.clone();
        let reload_path = file.path.clone();
        move || {
            trigger_reload(
                ReloadTarget {
                    client: reload_client.clone(),
                    actor,
                    session,
                    path: reload_path.clone(),
                    is_write_supported,
                },
                onsaved,
                reload,
                &save_handles,
            );
        }
    };

    let filename = file
        .path
        .rsplit('/')
        .next()
        .unwrap_or(&file.path)
        .to_owned();
    let download_url = with_download_param(&file.content_url);
    let lang = language_for_filename(&file.path).map(str::to_owned);
    let rich_label = match file.media_kind {
        MediaKind::Markdown => "Rendered",
        MediaKind::Json => "Tree",
        MediaKind::Csv => "Table",
        _ => "Preview",
    };

    rsx! {
        section {
            class: "workspace-editor",
            aria_label: "Workspace editor",
            onkeydown: {
                let save_client = client.clone();
                let save_file = file.clone();
                move |e| {
                    let mods = e.modifiers();
                    if (mods.ctrl() || mods.meta()) && !mods.alt() && !mods.shift()
                        && e.key().to_string().eq_ignore_ascii_case("s")
                    {
                        e.prevent_default();
                        e.stop_propagation();
                        trigger_save(save_client.clone(), actor, session, save_file.clone(), can_edit, onsaved, &save_handles);
                        return;
                    }
                    if e.key() == Key::Escape {
                        e.prevent_default();
                        e.stop_propagation();
                        if is_dirty { discard.set(true); } else { onclose.call(()); }
                    }
                }
            },
            EditorHeader {
                path: file.path.clone(),
                filename: filename.clone(),
                media_kind: file.media_kind,
                size: file.size,
                is_text: file.is_text,
                is_dirty,
                can_edit,
                is_busy: busy(),
                has_rich_mode,
                rich_label,
                download_url,
                mode,
                save_state,
                autosave_enabled,
                on_toggle_autosave: move |()| {
                    let next = !autosave_enabled();
                    autosave_enabled.set(next);
                    save_autosave_enabled(actor, next);
                    if next && is_dirty && !save_state.read().is_conflict() {
                        save_state.set(SaveState::Pending);
                        draft_generation += 1;
                    }
                },
                on_save: {
                    let save_client = client.clone();
                    let save_file = file.clone();
                    move |()| trigger_save(save_client.clone(), actor, session, save_file.clone(), can_edit, onsaved, &save_handles)
                },
                on_reload: move |()| reload.set(true),
                on_ask: {
                    let path = file.path.clone();
                    move |()| oncontext.call(selection_context(&path, &draft(), &input_id()))
                },
                on_close: move |()| if is_dirty { discard.set(true); } else { onclose.call(()); },
            }
            if let SaveState::Conflict(message) = save_state() {
                ConflictBanner {
                    message,
                    is_busy: busy(),
                    on_reload: { let f = reload_now.clone(); move |()| f() },
                    on_dismiss: move |()| save_state.set(SaveState::Idle),
                }
            }
            RecoveryBanner {
                state: banner(),
                on_discard: {
                    let path = file.path.clone();
                    let reset_version = disk_version.clone();
                    move |()| {
                        draft.set(baseline());
                        revision.set(reset_version.clone());
                        banner.set(RecoveryBannerState::Hidden);
                        if file_drafts.write().remove(session, &path) {
                            file_drafts.peek().save(actor);
                        }
                    }
                },
                on_dismiss: move |()| banner.set(RecoveryBannerState::Hidden),
                on_copy_status: move |copy_status: CopyStatus| {
                    if let RecoveryBannerState::ReadOnly { text, .. } = banner() {
                        banner.set(RecoveryBannerState::ReadOnly { text, copy_status });
                    }
                },
            }
            if file.is_text && !is_write_supported {
                p { class: "muted", "This session does not grant file editing. You can still read and copy this file." }
            }
            if let Some(line) = comment_line() {
                LineNotePanel { key: "note-{line}", path: file.path.clone(), line, oncontext, onclose: move |()| comment_line.set(None) }
            }
            EditorBody {
                file: file.clone(),
                filename: filename.clone(),
                lang,
                input_id: input_id(),
                source_id: source_id(),
                mode: mode(),
                has_rich_mode,
                can_edit,
                target_line: active_target_line(),
                draft,
                onedit: move |()| {
                    if autosave_enabled() && can_edit && !save_state.read().is_conflict() {
                        save_state.set(SaveState::Pending);
                        draft_generation += 1;
                    } else if matches!(save_state(), SaveState::Saved | SaveState::Error(_)) {
                        save_state.set(SaveState::Idle);
                    }
                },
                oncommentline: move |line| comment_line.set(Some(line)),
            }
            if let SaveState::Error(err) = save_state() { p { role: "status", class: "error", "{err}" } }
            if discard() {
                DiscardConfirm {
                    on_discard: {
                        let path = file.path.clone();
                        move |()| {
                            if file_drafts.write().remove(session, &path) {
                                file_drafts.peek().save(actor);
                            }
                            onclose.call(());
                        }
                    },
                    on_keep: move |()| discard.set(false),
                }
            }
            if reload() {
                ReloadConfirm { is_busy: busy(), on_reload: move |()| reload_now(), on_keep: move |()| reload.set(false) }
            }
        }
    }
}
