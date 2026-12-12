//! Validation for immutable container image references shared across boundaries.

mod error;
mod reference;

pub use error::ImageReferenceError;
pub use reference::{ensure_digest_pinned, sha256_hex};

#[cfg(test)]
mod tests;
