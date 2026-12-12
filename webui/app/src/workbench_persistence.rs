//! Workbench-level hydration, debounced reactive persistence, and pagehide flush hooks.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use dioxus::prelude::*;
use gatehouse_webui_model::{AttachmentUploadState, DraftAttachment};
use gatehouse_wire::{ActorId, RequestId, SessionAttachment, SessionId};
use mochiba_webui_component_attachments::draft_attachment_from_persisted;
use mochiba_webui_component_composer_mentions::Stash;
use mochiba_webui_provider_workbench::{
    ComposerDraftStore, FileDraftStore, LaunchPreferences, PageFlushListener, persistence::now_ms,
    save_launch_preferences,
};

const DEBOUNCE_MS: u32 = 250;

pub(crate) type DraftTextMap = BTreeMap<Option<SessionId>, String>;
pub(crate) type DraftAttachmentMap = BTreeMap<Option<SessionId>, Vec<DraftAttachment>>;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct TrackedDraftState {
    text: String,
    ready_attachment_ids: Vec<RequestId>,
    updated_at_ms: u64,
}

/// Preserves per-session `updated_at_ms` timestamps across snapshots so LRU eviction stays accurate.
#[derive(Debug, Default, Clone)]
pub(crate) struct ComposerDraftTracker {
    entries: BTreeMap<Option<SessionId>, TrackedDraftState>,
}

impl ComposerDraftTracker {
    pub(crate) fn from_store(store: &ComposerDraftStore) -> Self {
        let mut entries = BTreeMap::new();
        for (session, draft) in store.iter() {
            entries.insert(
                session,
                TrackedDraftState {
                    text: draft.text.clone(),
                    ready_attachment_ids: draft
                        .attachments
                        .iter()
                        .map(|att| att.attachment_id)
                        .collect(),
                    updated_at_ms: draft.updated_at_ms,
                },
            );
        }
        Self { entries }
    }

    /// Builds a bounded `ComposerDraftStore`, bumping `updated_at_ms` only for edited sessions.
    pub(crate) fn snapshot(
        &mut self,
        drafts: &DraftTextMap,
        attachments: &DraftAttachmentMap,
        now: u64,
    ) -> ComposerDraftStore {
        let mut keys: BTreeSet<Option<SessionId>> = drafts.keys().copied().collect();
        keys.extend(attachments.keys().copied());

        let mut prepared = Vec::with_capacity(keys.len());
        let mut live_keys = BTreeSet::new();
        for session in keys {
            let text = drafts.get(&session).cloned().unwrap_or_default();
            let ready = ready_attachments(attachments.get(&session));
            if text.trim().is_empty() && ready.is_empty() {
                self.entries.remove(&session);
                continue;
            }
            live_keys.insert(session);
            let ready_ids: Vec<RequestId> = ready.iter().map(|att| att.attachment_id).collect();
            let updated_at_ms = match self.entries.get(&session) {
                Some(prev) if prev.text == text && prev.ready_attachment_ids == ready_ids => {
                    prev.updated_at_ms
                }
                _ => {
                    self.entries.insert(
                        session,
                        TrackedDraftState {
                            text: text.clone(),
                            ready_attachment_ids: ready_ids,
                            updated_at_ms: now,
                        },
                    );
                    now
                }
            };
            prepared.push((session, text, ready, updated_at_ms));
        }
        self.entries
            .retain(|session, _| live_keys.contains(session));

        let mut store = ComposerDraftStore::default();
        for (session, text, ready, updated_at_ms) in prepared {
            store.set_draft(session, &text, ready, updated_at_ms);
        }
        // Drop entries that enforce_limits evicted so tracker memory stays bounded too.
        self.entries
            .retain(|session, _| store.get(*session).is_some());
        store
    }
}

fn ready_attachments(items: Option<&Vec<DraftAttachment>>) -> Vec<SessionAttachment> {
    let mut seen = BTreeSet::new();
    items
        .into_iter()
        .flatten()
        .filter_map(|item| match &item.state {
            AttachmentUploadState::Ready { meta } if seen.insert(meta.attachment_id) => {
                Some(meta.clone())
            }
            _ => None,
        })
        .collect()
}

/// Hydrates composer text, uploaded attachment maps, and LRU timestamp tracker from `localStorage`.
pub(crate) fn hydrate_composer_maps(
    actor_id: ActorId,
) -> (DraftTextMap, DraftAttachmentMap, ComposerDraftTracker) {
    let store = ComposerDraftStore::load(actor_id);
    let tracker = ComposerDraftTracker::from_store(&store);
    let mut texts = BTreeMap::new();
    let mut attachments = BTreeMap::new();
    for (session, draft) in store.iter() {
        if !draft.text.is_empty() {
            texts.insert(session, draft.text.clone());
        }
        if !draft.attachments.is_empty() {
            attachments.insert(
                session,
                draft
                    .attachments
                    .iter()
                    .cloned()
                    .map(draft_attachment_from_persisted)
                    .collect(),
            );
        }
    }
    (texts, attachments, tracker)
}

/// Mounts reactive persistence effects and synchronous `pagehide`/`beforeunload` flushing.
pub(crate) fn use_workbench_persistence(
    actor_id: ActorId,
    drafts: Signal<DraftTextMap>,
    attachment_drafts: Signal<DraftAttachmentMap>,
    tracker: ComposerDraftTracker,
    stash: Signal<Stash>,
    launch_preferences: Signal<LaunchPreferences>,
    file_drafts: Signal<FileDraftStore>,
) -> Rc<Cell<bool>> {
    let signed_out = use_hook(|| Rc::new(Cell::new(false)));
    let draft_tracker = use_hook(move || Rc::new(RefCell::new(tracker)));

    let composer_mounted = use_hook(|| Rc::new(Cell::new(false)));
    let composer_gen = use_hook(|| Rc::new(Cell::new(0_u64)));
    let composer_signed_out = Rc::clone(&signed_out);
    let composer_tracker = Rc::clone(&draft_tracker);
    use_effect(move || {
        let _texts = drafts.read();
        let _atts = attachment_drafts.read();
        if !composer_mounted.replace(true) || composer_signed_out.get() {
            return;
        }
        let next_gen = composer_gen.get().wrapping_add(1);
        composer_gen.set(next_gen);
        let gen_ref = Rc::clone(&composer_gen);
        let so = Rc::clone(&composer_signed_out);
        let tracker_ref = Rc::clone(&composer_tracker);
        spawn(async move {
            gloo_timers::future::TimeoutFuture::new(DEBOUNCE_MS).await;
            if gen_ref.get() != next_gen || so.get() {
                return;
            }
            if let (Ok(d), Ok(a), Ok(mut t)) = (
                drafts.try_peek(),
                attachment_drafts.try_peek(),
                tracker_ref.try_borrow_mut(),
            ) {
                t.snapshot(&d, &a, now_ms()).save(actor_id);
            }
        });
    });

    let stash_mounted = use_hook(|| Rc::new(Cell::new(false)));
    let stash_signed_out = Rc::clone(&signed_out);
    use_effect(move || {
        let current = stash.read();
        if !stash_mounted.replace(true) || stash_signed_out.get() {
            return;
        }
        current.save(actor_id);
    });

    let launch_mounted = use_hook(|| Rc::new(Cell::new(false)));
    let launch_signed_out = Rc::clone(&signed_out);
    use_effect(move || {
        let current = launch_preferences.read();
        if !launch_mounted.replace(true) || launch_signed_out.get() {
            return;
        }
        save_launch_preferences(actor_id, &current);
    });

    let files_mounted = use_hook(|| Rc::new(Cell::new(false)));
    let files_gen = use_hook(|| Rc::new(Cell::new(0_u64)));
    let files_signed_out = Rc::clone(&signed_out);
    use_effect(move || {
        let _current = file_drafts.read();
        if !files_mounted.replace(true) || files_signed_out.get() {
            return;
        }
        let next_gen = files_gen.get().wrapping_add(1);
        files_gen.set(next_gen);
        let gen_ref = Rc::clone(&files_gen);
        let so = Rc::clone(&files_signed_out);
        spawn(async move {
            gloo_timers::future::TimeoutFuture::new(DEBOUNCE_MS).await;
            if gen_ref.get() != next_gen || so.get() {
                return;
            }
            if let Ok(files) = file_drafts.try_peek() {
                files.save(actor_id);
            }
        });
    });

    let flush_signed_out = Rc::clone(&signed_out);
    let flush_tracker = Rc::clone(&draft_tracker);
    let _page_flush = use_hook(move || {
        Rc::new(PageFlushListener::new(move || {
            if flush_signed_out.get() {
                return;
            }
            if let (Ok(d), Ok(a), Ok(mut t)) = (
                drafts.try_peek(),
                attachment_drafts.try_peek(),
                flush_tracker.try_borrow_mut(),
            ) {
                t.snapshot(&d, &a, now_ms()).save(actor_id);
            }
            if let Ok(s) = stash.try_peek() {
                s.save(actor_id);
            }
            if let Ok(prefs) = launch_preferences.try_peek() {
                save_launch_preferences(actor_id, &prefs);
            }
            if let Ok(files) = file_drafts.try_peek() {
                files.save(actor_id);
            }
        }))
    });

    signed_out
}

#[cfg(test)]
mod tests {
    use super::*;
    use mochiba_webui_provider_workbench::persistence::MAX_COMPOSER_DRAFT_SESSIONS;

    #[test]
    fn tracker_preserves_per_session_timestamps_and_evicts_truly_oldest_session() {
        let mut store = ComposerDraftStore::default();
        let mut sessions = Vec::new();
        for idx in 0..MAX_COMPOSER_DRAFT_SESSIONS {
            let sid = SessionId::new();
            store.set_draft(
                Some(sid),
                &format!("draft {idx}"),
                Vec::new(),
                1_000 + idx as u64,
            );
            sessions.push(sid);
        }
        let mut tracker = ComposerDraftTracker::from_store(&store);
        let mut texts: DraftTextMap = sessions
            .iter()
            .enumerate()
            .map(|(idx, sid)| (Some(*sid), format!("draft {idx}")))
            .collect();
        let atts = DraftAttachmentMap::new();

        // Edit the oldest UUIDv7 session (sessions[0]) at t = 9_000; unchanged drafts keep 1_001..1_049.
        texts.insert(
            Some(sessions[0]),
            "actively edited oldest session".to_owned(),
        );
        let after_edit = tracker.snapshot(&texts, &atts, 9_000);
        assert_eq!(
            after_edit.get(Some(sessions[0])).unwrap().updated_at_ms,
            9_000
        );
        assert_eq!(
            after_edit.get(Some(sessions[1])).unwrap().updated_at_ms,
            1_001
        );

        // Adding a 51st session at t = 9_500 must evict sessions[1] (1_001), NOT edited sessions[0] (9_000).
        let extra = SessionId::new();
        texts.insert(Some(extra), "new 51st draft".to_owned());
        let after_cap = tracker.snapshot(&texts, &atts, 9_500);
        assert_eq!(after_cap.len(), MAX_COMPOSER_DRAFT_SESSIONS);
        assert!(
            after_cap.get(Some(sessions[0])).is_some(),
            "recently edited older session must not be evicted"
        );
        assert!(
            after_cap.get(Some(sessions[1])).is_none(),
            "stalest untouched session should be evicted"
        );
        assert!(after_cap.get(Some(extra)).is_some());
    }
}
