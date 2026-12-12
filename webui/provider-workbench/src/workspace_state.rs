use gatehouse_wire::{RequestId, SessionId};
use mochiba_webui_component_media::MediaKind;
use std::collections::BTreeMap;

/// An open workspace file buffered or streamed in the browser file viewer/editor.
#[derive(Clone, PartialEq, Eq)]
pub struct OpenFile {
    pub path: String,
    pub text: String,
    pub version: String,
    pub is_complete: bool,
    pub is_text: bool,
    pub size: u64,
    pub media_kind: MediaKind,
    pub content_url: String,
}

/// Pending file open request from transcript, diff view, or command palette.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingOpenFile {
    pub path: String,
    pub line: Option<u32>,
}

/// Pending diff navigation request scoped to a turn checkpoint or working-tree file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingDiffTarget {
    pub turn_sequence: Option<u64>,
    pub path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum WorkspaceTab {
    #[default]
    Files,
    File(String),
    Usage,
    Changes,
    AgentTools,
    Network,
    Ide,
    Preview,
}

/// Responsive viewport preset for the right-panel browser preview stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PreviewViewport {
    #[default]
    Desktop,
    Tablet,
    Mobile,
}

impl PreviewViewport {
    pub const ALL: [Self; 3] = [Self::Desktop, Self::Tablet, Self::Mobile];

    pub const fn width_px(self) -> Option<u16> {
        match self {
            Self::Desktop => None,
            Self::Tablet => Some(768),
            Self::Mobile => Some(390),
        }
    }

    pub const fn css_class(self) -> &'static str {
        match self {
            Self::Desktop => "viewport-desktop",
            Self::Tablet => "viewport-tablet",
            Self::Mobile => "viewport-mobile",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Desktop => "Desktop",
            Self::Tablet => "Tablet 768px",
            Self::Mobile => "Mobile 390px",
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Document {
    pub file: OpenFile,
    pub is_write_supported: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub struct SessionWorkspace {
    pub active: WorkspaceTab,
    pub documents: Vec<Document>,
    pub directory: String,
    pub is_ide_open: bool,
    pub is_preview_open: bool,
    pub preview_port: String,
    pub preview_path: String,
    pub preview_viewport: PreviewViewport,
    pub active_preview_id: Option<RequestId>,
    pub pending_open_target: Option<PendingOpenFile>,
    pub pending_diff: Option<PendingDiffTarget>,
    pub open_target_lines: BTreeMap<String, (u32, u64)>,
    target_line_nonce: u64,
}

impl Default for SessionWorkspace {
    fn default() -> Self {
        Self {
            active: WorkspaceTab::default(),
            documents: Vec::new(),
            directory: String::new(),
            is_ide_open: false,
            is_preview_open: false,
            preview_port: "3000".into(),
            preview_path: "/".into(),
            preview_viewport: PreviewViewport::Desktop,
            active_preview_id: None,
            pending_open_target: None,
            pending_diff: None,
            open_target_lines: BTreeMap::new(),
            target_line_nonce: 0,
        }
    }
}

impl SessionWorkspace {
    pub fn open(&mut self, document: Document) {
        let path = document.file.path.clone();
        if !self.documents.iter().any(|entry| entry.file.path == path) {
            self.documents.push(document);
        }
        self.active = WorkspaceTab::File(path);
    }

    pub fn close(&mut self, path: &str) {
        self.documents.retain(|entry| entry.file.path != path);
        self.open_target_lines.remove(path);
        if self.active == WorkspaceTab::File(path.into()) {
            self.active = WorkspaceTab::Files;
        }
    }

    /// Requests opening a workspace file and optionally jumping to a 1-based line number.
    pub fn request_open_file(&mut self, path: String, line: Option<u32>) {
        self.pending_open_target = Some(PendingOpenFile { path, line });
    }

    /// Records a target line jump for an open file tab with a monotonic trigger nonce.
    pub fn set_target_line(&mut self, path: &str, line: u32) {
        self.target_line_nonce = self.target_line_nonce.saturating_add(1);
        self.open_target_lines
            .insert(path.to_owned(), (line, self.target_line_nonce));
    }

    /// Switches to the Changes tab and queues a turn-scoped or working-tree diff selection.
    pub fn request_open_diff(&mut self, turn_sequence: Option<u64>, path: Option<String>) {
        self.active = WorkspaceTab::Changes;
        self.pending_diff = Some(PendingDiffTarget {
            turn_sequence,
            path,
        });
    }

    pub fn rename(&mut self, session: SessionId, old: &str, new: &str) {
        let prefix = format!("{old}/");
        for document in &mut self.documents {
            let updated = if document.file.path == old {
                Some(new.to_owned())
            } else {
                document
                    .file
                    .path
                    .strip_prefix(&prefix)
                    .map(|rest| format!("{new}/{rest}"))
            };
            if let Some(next_path) = updated {
                let classified = mochiba_webui_component_media::classify_media(None, &next_path);
                document.file.media_kind =
                    if !document.file.is_text && !classified.is_binary_stream() {
                        MediaKind::Binary
                    } else {
                        classified
                    };
                document.file.content_url =
                    gatehouse_webui_api::workspace_content_url(session, &next_path, false);
                document.file.path = next_path;
            }
        }
        if let Some(entry) = self.open_target_lines.remove(old) {
            self.open_target_lines.insert(new.to_owned(), entry);
        }
        if let WorkspaceTab::File(active) = &self.active {
            if active == old {
                self.active = WorkspaceTab::File(new.into());
            } else if let Some(rest) = active.strip_prefix(&prefix) {
                self.active = WorkspaceTab::File(format!("{new}/{rest}"));
            }
        }
    }
}

#[derive(Clone, PartialEq, Eq, Default)]
pub struct Workspaces(pub BTreeMap<SessionId, SessionWorkspace>);

#[derive(Clone, PartialEq, Eq)]
pub struct LaunchPreferences {
    pub account: String,
    pub is_runtime_account_explicit: bool,
    pub model: String,
    pub workspace: String,
    pub profile: String,
    pub is_profile_explicit: bool,
    pub approval_policy: Option<gatehouse_wire::ApprovalPolicy>,
    pub harness: String,
    pub acp_agent_id: String,
}

impl Default for LaunchPreferences {
    fn default() -> Self {
        Self {
            account: String::new(),
            is_runtime_account_explicit: false,
            model: String::new(),
            workspace: String::new(),
            profile: String::new(),
            is_profile_explicit: false,
            approval_policy: None,
            harness: "claude".into(),
            acp_agent_id: String::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_updates_path_media_kind_and_content_url() {
        let session = SessionId::new();
        let mut ws = SessionWorkspace::default();
        ws.open(Document {
            file: OpenFile {
                path: "docs/notes.txt".into(),
                text: "hello".into(),
                version: "v1".into(),
                is_complete: true,
                is_text: true,
                size: 5,
                media_kind: MediaKind::Text,
                content_url: gatehouse_webui_api::workspace_content_url(
                    session,
                    "docs/notes.txt",
                    false,
                ),
            },
            is_write_supported: true,
        });

        ws.rename(session, "docs/notes.txt", "docs/readme.md");
        assert_eq!(ws.active, WorkspaceTab::File("docs/readme.md".into()));
        let doc = &ws.documents[0].file;
        assert_eq!(doc.path, "docs/readme.md");
        assert_eq!(doc.media_kind, MediaKind::Markdown);
        assert!(doc.content_url.contains("docs%2Freadme.md"));
    }

    #[test]
    fn request_open_diff_switches_to_changes_and_sets_target() {
        let mut ws = SessionWorkspace::default();
        ws.request_open_diff(Some(14), Some("src/lib.rs".into()));
        assert_eq!(ws.active, WorkspaceTab::Changes);
        assert_eq!(
            ws.pending_diff,
            Some(PendingDiffTarget {
                turn_sequence: Some(14),
                path: Some("src/lib.rs".into()),
            })
        );
    }

    #[test]
    fn request_open_file_and_target_line_nonce_advance() {
        let mut ws = SessionWorkspace::default();
        ws.request_open_file("src/main.rs".into(), Some(42));
        assert_eq!(
            ws.pending_open_target,
            Some(PendingOpenFile {
                path: "src/main.rs".into(),
                line: Some(42),
            })
        );
        ws.set_target_line("src/main.rs", 42);
        let first = ws.open_target_lines.get("src/main.rs").copied();
        ws.set_target_line("src/main.rs", 42);
        let second = ws.open_target_lines.get("src/main.rs").copied();
        assert_eq!(first.map(|(line, _)| line), Some(42));
        assert!(second.unwrap().1 > first.unwrap().1);
    }

    #[test]
    fn preview_viewport_presets_and_workspace_defaults_persist_across_tab_switches() {
        assert_eq!(PreviewViewport::Desktop.width_px(), None);
        assert_eq!(PreviewViewport::Tablet.width_px(), Some(768));
        assert_eq!(PreviewViewport::Mobile.width_px(), Some(390));
        assert_eq!(PreviewViewport::Desktop.css_class(), "viewport-desktop");
        assert_eq!(PreviewViewport::Tablet.css_class(), "viewport-tablet");
        assert_eq!(PreviewViewport::Mobile.css_class(), "viewport-mobile");

        let preview_id = RequestId::new();
        let mut ws = SessionWorkspace::default();
        assert!(!ws.is_preview_open);
        assert_eq!(ws.preview_port, "3000");
        assert_eq!(ws.preview_path, "/");
        assert_eq!(ws.preview_viewport, PreviewViewport::Desktop);
        assert_eq!(ws.active_preview_id, None);

        ws.active = WorkspaceTab::Preview;
        ws.is_preview_open = true;
        ws.preview_port = "5173".into();
        ws.preview_path = "/app".into();
        ws.preview_viewport = PreviewViewport::Mobile;
        ws.active_preview_id = Some(preview_id);

        // Switching to Files/Changes preserves preview mount and settings.
        ws.active = WorkspaceTab::Changes;
        assert!(ws.is_preview_open);
        assert_eq!(ws.preview_port, "5173");
        assert_eq!(ws.preview_path, "/app");
        assert_eq!(ws.preview_viewport, PreviewViewport::Mobile);
        assert_eq!(ws.active_preview_id, Some(preview_id));
    }
}
