mod client;
mod protocol;
mod reader;

pub use client::SupervisorClient;
pub(crate) use client::SupervisorConnectError;
pub(crate) use protocol::SupervisorSignal;
pub use protocol::{SupervisorEvent, SupervisorRequest};
pub(crate) use reader::{MAX_FRAME_BYTES, read_bounded_line};
