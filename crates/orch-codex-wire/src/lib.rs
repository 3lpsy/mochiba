//! Bounded wire contracts for the stable Codex app-server JSON-RPC surface.

mod answers;
mod error;
mod interaction;
mod message;
mod notification;
mod request;
mod response;
mod validation;

pub use answers::{approval_result, mcp_input_result, user_input_result};
pub use error::WireError;
pub use interaction::{InteractionKind, ServerInteraction};
pub use message::{
    IncomingMessage, RpcError, RpcId, RpcNotification, RpcRequest, RpcResponse, error_response,
};
pub use notification::{CodexNotification, ItemLifecycle, TurnLifecycle, UsageUpdate};
pub use request::{
    ApprovalPolicy, InitializeParams, ModelListParams, SandboxMode, ThreadConfig,
    ThreadResumeParams, ThreadStartParams, TurnInterruptParams, TurnStartParams, UserInput,
};
pub use response::{InitializeResponse, ModelListResponse, ThreadResponse, TurnResponse};
pub use validation::{MAX_JSON_LINE_BYTES, MAX_OPAQUE_BYTES, MAX_TEXT_BYTES};

#[cfg(test)]
mod tests;

mod turn;

pub use turn::{CollaborationMode, SandboxPolicy, TurnSteerParams};
