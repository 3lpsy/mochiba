//! Session attachment classification, preview generation, authorization, and lifecycle.

mod access;
mod detect;
mod headers;
mod lifecycle;
mod raster;
mod service;
#[cfg(test)]
mod tests;
mod upload;

pub use detect::{DetectedMedia, classify};
pub use headers::{ContentHeaders, content_headers};
pub use lifecycle::SweepStats;
pub use service::{MAX_SESSION_ATTACHMENT_BYTES, MAX_SESSION_ATTACHMENTS, SessionAttachments};
