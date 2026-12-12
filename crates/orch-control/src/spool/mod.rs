pub(crate) mod files;
mod model;

pub(crate) use model::Spool;
pub use model::SpoolIdentity;

#[cfg(test)]
mod tests;
