//! Deterministic runtime and driver doubles for isolated orchestrator tests.

mod backend;
mod driver;
mod process;
mod script;

pub use backend::ScriptedBackend;
pub use driver::{StubDriver, StubSession};
pub use script::{ProcessScript, ScriptedFailure};

#[cfg(test)]
mod tests;
