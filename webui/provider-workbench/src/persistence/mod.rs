mod composer;
mod file_drafts;
mod launch_prefs;
mod stash;
mod storage;

#[cfg(test)]
mod tests;

pub use composer::{
    ComposerDraftStore, MAX_COMPOSER_DRAFT_ATTACHMENTS, MAX_COMPOSER_DRAFT_SESSIONS,
    MAX_COMPOSER_DRAFT_TEXT_BYTES, MAX_COMPOSER_DRAFT_TOTAL_BYTES, PersistedComposerDraft,
};
pub use file_drafts::{
    FileDraft, FileDraftStore, MAX_FILE_DRAFT_BYTES, MAX_FILE_DRAFTS, MAX_FILE_DRAFTS_TOTAL_BYTES,
};
pub use launch_prefs::{
    PersistedLaunchPreferences, load_launch_preferences, load_launch_preferences_with,
    save_launch_preferences, save_launch_preferences_with,
};
pub use stash::{
    ComposerStashStore, MAX_STASH_ATTACHMENTS, MAX_STASH_ENTRIES, MAX_STASH_TEXT_BYTES,
    MAX_STASH_TOTAL_BYTES, StashEntry,
};
pub use storage::{
    BrowserStorage, PageFlushListener, SCHEMA_VERSION, StorageBackend, StorageError,
    clear_push_device_id, clear_push_device_id_with, clear_user_persistence,
    clear_user_persistence_with, key_composer_drafts, key_composer_stash, key_file_drafts,
    key_launch_prefs, key_push_device_id, load_push_device_id, load_push_device_id_with, now_ms,
    save_push_device_id, save_push_device_id_with,
};
