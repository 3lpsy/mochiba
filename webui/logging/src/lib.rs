//! Browser logging owns console output, the existing tracing error channel and the application panic hook.
#[cfg(any(target_arch = "wasm32", test))]
mod errors;
mod install;
#[cfg(target_arch = "wasm32")]
mod web;

pub use install::{ensure_panic_hook, init};
pub use tracing::{debug, error, info, trace, warn};
