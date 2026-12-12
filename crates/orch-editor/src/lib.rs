//! A session-owned code-server process with a private socket and clean environment.
mod process;
pub use process::Editor;
#[cfg(test)]
mod tests;

mod diagnostics;
