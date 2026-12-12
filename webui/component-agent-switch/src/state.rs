use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Conversation};
use gatehouse_wire::SessionId;
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
pub(super) struct ConversationUpdates {
    pub value: Signal<Option<Conversation>>,
    revision: Signal<u64>,
}
impl ConversationUpdates {
    pub fn accept(mut self, value: Conversation) {
        let next = self.revision.peek().wrapping_add(1);
        self.revision.set(next);
        self.value.set(Some(value));
    }
}

/// Keeps the conversation route stable while the active agent session changes.
pub fn use_conversation(
    client: Client,
    selected: Signal<Option<SessionId>>,
) -> Signal<Option<Conversation>> {
    let mut conversation = use_signal(|| None::<Conversation>);
    let revision = use_signal(|| 0_u64);
    use_context_provider(|| ConversationUpdates {
        value: conversation,
        revision,
    });
    let mut drafts = use_context::<Signal<BTreeMap<Option<SessionId>, String>>>();
    let mut images = use_context::<
        Signal<BTreeMap<Option<SessionId>, Vec<gatehouse_webui_model::DraftAttachment>>>,
    >();
    let mut workspaces = use_context::<Signal<mochiba_webui_provider_workbench::Workspaces>>();
    let mut files = use_context::<Signal<mochiba_webui_provider_workbench::FileDraftStore>>();
    let gate = use_context::<mochiba_webui_provider_workbench::polling::PollGate>();
    use_resource(move || {
        let selected = selected();
        let client = client.clone();
        conversation.set(None);
        async move {
            let Some(root) = selected else {
                return;
            };
            let mut active = root;
            let mut has_loaded = false;
            loop {
                gate.wait(Some(root)).await;
                let request_revision = *revision.peek();
                match client.conversation(root).await {
                    Ok(next) => {
                        if request_revision != *revision.peek() {
                            continue;
                        }
                        if next.active_session_id != active
                            && (has_loaded
                                || (!drafts.peek().contains_key(&Some(next.active_session_id))
                                    && !images.peek().contains_key(&Some(next.active_session_id))))
                        {
                            let destination = next.active_session_id;
                            let draft = drafts
                                .peek()
                                .get(&Some(active))
                                .cloned()
                                .unwrap_or_default();
                            drafts.write().insert(Some(destination), draft);
                            let mut picked = images
                                .peek()
                                .get(&Some(active))
                                .cloned()
                                .unwrap_or_default();
                            gatehouse_webui_model::migrate_draft_attachments_for_session(
                                &mut picked,
                                destination,
                            );
                            images.write().insert(Some(destination), picked);
                            let workspace = workspaces
                                .peek()
                                .0
                                .get(&active)
                                .cloned()
                                .unwrap_or_default();
                            workspaces.write().0.insert(destination, workspace);
                            files.write().migrate_session(active, destination);
                        }
                        active = next.active_session_id;
                        has_loaded = true;
                        conversation.set(Some(next));
                    }
                    Err(error) => gate.failed(Some(root), error),
                }
                gloo_timers::future::TimeoutFuture::new(1000).await;
            }
        }
    });
    conversation
}
