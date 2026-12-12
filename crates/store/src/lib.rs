//! Bounded document persistence. Callers authorize domain operations before using this store.

mod copy;
mod error;
mod failure;
mod journal;
mod model;
mod purge;
mod store;
mod transaction;
mod validation;

pub use error::StoreError;
pub use failure::DatabaseFailure;
pub use journal::SqliteJournal;
pub use model::{Change, ChangeResult, Document, Page};
pub use store::Store;
pub use validation::{
    MAX_BATCH_BYTES, MAX_CHANGES, MAX_DOCUMENT_BYTES, MAX_LIST_LIMIT, is_record_name,
};

#[cfg(test)]
mod tests;

mod search;
