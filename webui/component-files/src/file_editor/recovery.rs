//! Recovery banner and pure-Rust recovery resolution for persisted workspace file drafts.

use dioxus::prelude::*;
use mochiba_webui_provider_workbench::{FileDraft, OpenFile};

/// Resolved draft recovery state when opening a workspace file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RecoveryOutcome {
    None,
    PruneIdentical,
    Editable {
        text: String,
        base_version: String,
        is_stale: bool,
    },
    ReadOnly {
        text: String,
    },
}

/// One-time initial state computed on `FileEditor` mount to avoid render-body cloning/mutation.
pub(crate) struct InitialEditorState {
    pub(crate) text: String,
    pub(crate) version: String,
    pub(crate) banner: RecoveryBannerState,
    pub(crate) open_in_edit: bool,
    pub(crate) should_prune_identical: bool,
}

pub(crate) fn initial_editor_state(
    saved: Option<&FileDraft>,
    file: &OpenFile,
    can_edit: bool,
) -> InitialEditorState {
    match resolve_recovery(saved, &file.text, &file.version, can_edit) {
        RecoveryOutcome::Editable {
            text,
            base_version,
            is_stale,
        } => InitialEditorState {
            text,
            version: base_version,
            banner: RecoveryBannerState::Editable { is_stale },
            open_in_edit: true,
            should_prune_identical: false,
        },
        RecoveryOutcome::ReadOnly { text } => InitialEditorState {
            text: file.text.clone(),
            version: file.version.clone(),
            banner: RecoveryBannerState::ReadOnly {
                text,
                copy_status: CopyStatus::Ready,
            },
            open_in_edit: false,
            should_prune_identical: false,
        },
        RecoveryOutcome::PruneIdentical => InitialEditorState {
            text: file.text.clone(),
            version: file.version.clone(),
            banner: RecoveryBannerState::Hidden,
            open_in_edit: false,
            should_prune_identical: true,
        },
        RecoveryOutcome::None => InitialEditorState {
            text: file.text.clone(),
            version: file.version.clone(),
            banner: RecoveryBannerState::Hidden,
            open_in_edit: false,
            should_prune_identical: false,
        },
    }
}

/// Decides how to handle a persisted `FileDraft` against the live file contents and permissions.
pub(crate) fn resolve_recovery(
    saved: Option<&FileDraft>,
    live_text: &str,
    live_version: &str,
    can_edit: bool,
) -> RecoveryOutcome {
    let Some(draft) = saved else {
        return RecoveryOutcome::None;
    };
    if draft.text == live_text {
        return RecoveryOutcome::PruneIdentical;
    }
    if can_edit {
        RecoveryOutcome::Editable {
            text: draft.text.clone(),
            base_version: draft.base_version.clone(),
            is_stale: draft.base_version != live_version,
        }
    } else {
        RecoveryOutcome::ReadOnly {
            text: draft.text.clone(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CopyStatus {
    Ready,
    Copied,
    Unavailable,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum RecoveryBannerState {
    Hidden,
    Editable {
        is_stale: bool,
    },
    ReadOnly {
        text: String,
        copy_status: CopyStatus,
    },
}

#[component]
pub(crate) fn RecoveryBanner(
    state: RecoveryBannerState,
    on_discard: EventHandler<()>,
    on_dismiss: EventHandler<()>,
    on_copy_status: EventHandler<CopyStatus>,
) -> Element {
    match state {
        RecoveryBannerState::Hidden => rsx! {},
        RecoveryBannerState::Editable { is_stale } => rsx! {
            div { class: "editor-recovery-banner", role: "status",
                p {
                    if is_stale {
                        "Recovered unsaved draft (file changed on disk since this draft was saved)"
                    } else {
                        "Recovered unsaved draft"
                    }
                }
                div { class: "editor-recovery-actions",
                    button {
                        r#type: "button",
                        onclick: move |_| on_discard.call(()),
                        "Discard draft"
                    }
                    button {
                        r#type: "button",
                        onclick: move |_| on_dismiss.call(()),
                        "Dismiss"
                    }
                }
            }
        },
        RecoveryBannerState::ReadOnly { text, copy_status } => rsx! {
            div { class: "editor-recovery-banner is-readonly", role: "status",
                p {
                    if copy_status == CopyStatus::Unavailable {
                        "Unsaved draft recovered (session is read-only; clipboard unavailable in this context)"
                    } else {
                        "Unsaved draft recovered (session is read-only)"
                    }
                }
                div { class: "editor-recovery-actions",
                    button {
                        r#type: "button",
                        onclick: move |_| {
                            let Some(clipboard) = web_sys::window()
                                .map(|w| w.navigator().clipboard())
                                .filter(|c| !c.is_undefined() && !c.is_null())
                            else {
                                on_copy_status.call(CopyStatus::Unavailable);
                                return;
                            };
                            let promise = clipboard.write_text(&text);
                            spawn(async move {
                                let status = if wasm_bindgen_futures::JsFuture::from(promise).await.is_ok() {
                                    CopyStatus::Copied
                                } else {
                                    CopyStatus::Unavailable
                                };
                                on_copy_status.call(status);
                            });
                        },
                        match copy_status {
                            CopyStatus::Copied => "Copied",
                            CopyStatus::Unavailable => "Copy unavailable",
                            CopyStatus::Ready => "Copy draft",
                        }
                    }
                    button {
                        r#type: "button",
                        onclick: move |_| on_discard.call(()),
                        "Discard draft"
                    }
                }
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gatehouse_wire::SessionId;

    fn sample_draft(text: &str, base_version: &str) -> FileDraft {
        FileDraft {
            session_id: SessionId::new(),
            path: "src/lib.rs".into(),
            base_version: base_version.into(),
            text: text.into(),
            updated_at_ms: 100,
        }
    }

    #[test]
    fn identical_text_prunes_with_no_banner() {
        let draft = sample_draft("same", "v1");
        assert_eq!(
            resolve_recovery(Some(&draft), "same", "v1", true),
            RecoveryOutcome::PruneIdentical
        );
    }

    #[test]
    fn editable_recovery_detects_stale_base_version() {
        let draft = sample_draft("edited", "v1");
        assert_eq!(
            resolve_recovery(Some(&draft), "disk", "v2", true),
            RecoveryOutcome::Editable {
                text: "edited".into(),
                base_version: "v1".into(),
                is_stale: true,
            }
        );
        assert_eq!(
            resolve_recovery(Some(&draft), "disk", "v1", true),
            RecoveryOutcome::Editable {
                text: "edited".into(),
                base_version: "v1".into(),
                is_stale: false,
            }
        );
    }

    #[test]
    fn readonly_recovery_preserves_readonly_mode_and_text() {
        let draft = sample_draft("edited while active", "v1");
        assert_eq!(
            resolve_recovery(Some(&draft), "disk", "v1", false),
            RecoveryOutcome::ReadOnly {
                text: "edited while active".into(),
            }
        );
    }
}
