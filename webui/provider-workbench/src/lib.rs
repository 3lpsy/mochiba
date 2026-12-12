mod background;
mod compose_state;
mod editor_guard;
pub mod fs;
pub mod navigation;
pub mod persistence;
pub mod polling;
mod session;
mod voice;
mod worker;
mod workspace_state;
mod worktree;

pub use background::{BackgroundLaunch, BackgroundLaunchStatus, BackgroundLaunches, VoiceTriggers};
pub use compose_state::{PendingCommand, PendingCommands};
pub use editor_guard::UnloadGuard;
pub use persistence::{
    ComposerDraftStore, ComposerStashStore, FileDraft, FileDraftStore, PageFlushListener,
    PersistedComposerDraft, StashEntry, clear_push_device_id, clear_user_persistence,
    load_launch_preferences, load_push_device_id, save_launch_preferences, save_push_device_id,
};
pub use polling::PollGate;
pub use session::{effective_end_status, is_phone, session_label};
pub use voice::{
    CompletedAssistantReply, DEFAULT_MIN_SPEECH_MS, DEFAULT_SILENCE_TIMEOUT_MS,
    DEFAULT_VAD_THRESHOLD, DEFAULT_VOICE_SPEED, MAX_SILENCE_TIMEOUT_MS, MAX_SPEECH_MS_UPPER,
    MAX_VAD_THRESHOLD, MAX_VOICE_SPEED, MIN_SILENCE_TIMEOUT_MS, MIN_SPEECH_MS_LOWER,
    MIN_VAD_THRESHOLD, MIN_VOICE_SPEED, VOICE_PREFERENCES_STORAGE_KEY, VoicePreferences,
    VoiceTurnOutcome,
};
pub use worker::WorkerTarget;
pub use workspace_state::{
    Document, LaunchPreferences, OpenFile, PendingDiffTarget, PendingOpenFile, PreviewViewport,
    SessionWorkspace, WorkspaceTab, Workspaces,
};
pub use worktree::WorktreeRequests;
