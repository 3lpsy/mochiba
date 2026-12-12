//! Workspace file viewer and editor with rich previews, highlighted source, and 3-layer editing.

mod autosave;
mod body;
mod code_editor;
mod header;
mod hooks;
mod line_note;
mod recovery;
mod save_actions;
mod view;

pub(crate) use view::FileEditor;
