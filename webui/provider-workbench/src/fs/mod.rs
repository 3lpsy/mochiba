//! Runtime filesystem RPC helpers, typed errors, and chunked workspace file reader.

mod read;
mod request;
#[cfg(test)]
mod tests;

pub use read::{MAX_EDITABLE_TEXT_BYTES, SINGLE_SHOT_MAX_BYTES, open_workspace_file};
pub use request::{FsError, execute_request, execute_request_typed, request, request_typed};
