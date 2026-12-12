mod registry;
mod secret;
#[cfg(test)]
mod tests;

pub use registry::{Connection, DynamicConnectionSpec, Registry};
pub(crate) use secret::is_https;
pub use secret::static_connection_id;
