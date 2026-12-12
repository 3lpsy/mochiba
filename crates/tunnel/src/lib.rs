//! Purpose-bound stream grants and bounded relay mechanics. Callers own identity and destination policy.
mod authority;
mod error;
mod model;
mod relay;

pub use authority::{RelayAuthority, RelayPermit};
pub use error::RelayError;
pub use model::{RelayEgress, RelayGrant, RelayLimits, RelayPurpose, RelayScope};
pub use relay::RelayUsage;

#[cfg(test)]
mod tests;
