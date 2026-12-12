//! Signed-in browser telemetry. Deployment settings and identity arrive only through the existing browser session.
mod error;
mod session;
#[cfg(test)]
mod tests;
#[cfg(target_arch = "wasm32")]
mod web;

pub use error::{ClientError, ClientErrorKind, fields_json, report_error};
pub use session::{apply_session, clear_user};
