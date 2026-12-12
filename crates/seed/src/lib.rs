//! Declarative setup applied at server start through the administrator's own service functions.
mod accounts;
mod apply;
mod error;
mod files;
mod model;

pub use apply::{Outcome, apply};
pub use error::SeedError;
pub use model::SeedFile;

#[cfg(test)]
mod tests;
