//! Claude Code stream-json wire contracts.

mod error;
mod input;
mod output;
mod validation;

pub use error::ClaudeWireError;
pub use input::ClaudeInput;
pub use output::{
    ClaudeContentBlock, ClaudeControlRequest, ClaudeInit, ClaudeMessage, ClaudeOutput,
    ClaudePermissionRequest, ClaudeResult, ClaudeStreamDelta, ClaudeStreamEvent, ClaudeSystemEvent,
    ClaudeUnknown, ClaudeUsage,
};
pub use validation::ensure_session_id;

#[cfg(test)]
mod tests;
