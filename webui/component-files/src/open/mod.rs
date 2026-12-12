//! Workspace file loader (`Stat`/`Read`/`ReadChunk`) and saver (`Write`/chunked overwrite).

mod read;
mod save;

pub(crate) use read::open_workspace_file;
pub(crate) use save::save_workspace_file;
