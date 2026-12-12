//! Ownership and mode checks for key material, with errors that name the refused check.
mod check;
mod refusal;

pub use check::{FileKind, ensure_private};
pub use refusal::{FileCheck, FileRefusal};

#[cfg(test)]
mod tests;
