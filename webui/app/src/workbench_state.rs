//! Context-provider bootstrap for root `Workbench` state surviving navigation and view switches.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;

use dioxus::prelude::*;
use gatehouse_webui_api::SessionEndStatus;
use gatehouse_wire::{ActorId, SessionId};
use mochiba_webui_component_requests::Requests;
use mochiba_webui_component_workbench_chrome::Terminals;
use mochiba_webui_provider_workbench::{
    BackgroundLaunches, FileDraftStore, LaunchPreferences, PendingCommands, VoicePreferences,
    VoiceTriggers, VoiceTurnOutcome, Workspaces, WorktreeRequests, load_launch_preferences,
};

pub(crate) struct WorkbenchContexts {
    pub drafts: Signal<BTreeMap<Option<SessionId>, String>>,
    pub workspace_state: Signal<Workspaces>,
    pub requests: Signal<Requests>,
    pub launch_preferences: Signal<LaunchPreferences>,
    pub background_launches: BackgroundLaunches,
    pub voice_triggers: VoiceTriggers,
    pub terminals: Signal<Terminals>,
    pub endings: Signal<BTreeMap<SessionId, SessionEndStatus>>,
    pub signed_out: Rc<Cell<bool>>,
}

/// Registers all shared workbench Dioxus context providers and reload guards for `actor`.
pub(crate) fn use_workbench_contexts(actor: ActorId) -> WorkbenchContexts {
    use_context_provider(WorktreeRequests::new);
    let stash = use_context_provider(|| {
        Signal::new(mochiba_webui_component_composer_mentions::Stash::load(
            actor,
        ))
    });
    let (initial_texts, initial_attachments, initial_tracker) =
        use_hook(|| crate::workbench_persistence::hydrate_composer_maps(actor));
    let drafts = use_context_provider(|| Signal::new(initial_texts));
    let attachment_drafts = use_context_provider(|| Signal::new(initial_attachments));
    use_context_provider(mochiba_webui_component_attachments::AttachmentHandles::default);
    use_context_provider(|| Signal::new(PendingCommands::default()));
    let file_drafts = use_context_provider(|| Signal::new(FileDraftStore::load(actor)));
    let workspace_state = use_context_provider(|| Signal::new(Workspaces::default()));
    let requests = use_context_provider(|| Signal::new(Requests::default()));
    let launch_preferences = use_context_provider(|| Signal::new(load_launch_preferences(actor)));
    let signed_out = crate::workbench_persistence::use_workbench_persistence(
        actor,
        drafts,
        attachment_drafts,
        initial_tracker,
        stash,
        launch_preferences,
        file_drafts,
    );
    let background_launches = use_context_provider(BackgroundLaunches::new);
    let voice_triggers = use_context_provider(VoiceTriggers::new);
    use_context_provider(|| Signal::new(mochiba_webui_command_palette::Keybindings::load(actor)));
    use_context_provider(|| Signal::new(VoicePreferences::load()));
    use_context_provider(|| Signal::new(BTreeMap::<SessionId, VoiceTurnOutcome>::new()));
    let terminals = use_context_provider(|| Signal::new(Terminals::load(actor)));
    let profile_drafts =
        use_context_provider(|| Signal::new(gatehouse_webui_settings::ProfileDrafts::default()));
    let management_drafts =
        use_context_provider(|| Signal::new(gatehouse_webui_settings::ManagementDrafts::default()));
    let _profile_reload = use_hook(move || {
        std::rc::Rc::new(gatehouse_webui_settings::ProfileReloadGuard::new(
            move || profile_drafts.read().is_dirty() || management_drafts.read().is_dirty(),
        ))
    });
    let endings =
        use_context_provider(|| Signal::new(BTreeMap::<SessionId, SessionEndStatus>::new()));
    WorkbenchContexts {
        drafts,
        workspace_state,
        requests,
        launch_preferences,
        background_launches,
        voice_triggers,
        terminals,
        endings,
        signed_out,
    }
}
