use dioxus::prelude::*;
use gatehouse_webui_model::DraftAttachment;
use gatehouse_wire::SessionId;
use std::collections::BTreeMap;

pub struct Drafts {
    pub text: Signal<String>,
    pub attachments: Signal<Vec<DraftAttachment>>,
    pub texts_by_session: Signal<BTreeMap<Option<SessionId>, String>>,
    pub attachments_by_session: Signal<BTreeMap<Option<SessionId>, Vec<DraftAttachment>>>,
}

pub fn use_drafts(session: Option<SessionId>) -> Drafts {
    let drafts = use_context::<Signal<BTreeMap<Option<SessionId>, String>>>();
    let mut text = use_signal(move || drafts.read().get(&session).cloned().unwrap_or_default());
    use_effect(move || {
        let value = drafts.read().get(&session).cloned().unwrap_or_default();
        if *text.peek() != value {
            text.set(value);
        }
    });
    let mut attachment_drafts =
        use_context::<Signal<BTreeMap<Option<SessionId>, Vec<DraftAttachment>>>>();
    let mut attachments = use_signal(move || {
        attachment_drafts
            .read()
            .get(&session)
            .cloned()
            .unwrap_or_default()
    });
    use_effect(move || {
        let current = attachments();
        let existing = attachment_drafts.peek().get(&session).cloned();
        if current.is_empty() {
            if existing.is_some() {
                attachment_drafts.write().remove(&session);
            }
        } else if existing.as_ref() != Some(&current) {
            attachment_drafts.write().insert(session, current);
        }
    });
    use_effect(move || {
        let map_value = attachment_drafts
            .read()
            .get(&session)
            .cloned()
            .unwrap_or_default();
        if *attachments.peek() != map_value {
            attachments.set(map_value);
        }
    });
    Drafts {
        text,
        attachments,
        texts_by_session: drafts,
        attachments_by_session: attachment_drafts,
    }
}
