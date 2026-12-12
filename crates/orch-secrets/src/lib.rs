//! Credential authorization and scoped delivery at the process launch boundary.

mod authorization;
mod backend;
mod delivery;
mod error;
mod provider_env;
mod refresh;
mod registry;

pub use authorization::{
    AccessFacts, CredentialPolicy, CredentialUseGrant, SessionCredentialScope, authorize,
};
pub use backend::CredentialBackend;
pub use delivery::{
    AuthorizedCredentialBroker, CredentialAuthority, CredentialBroker, CredentialSource,
    SessionSecrets,
};
pub use error::SecretError;
pub use refresh::{AuthRefresher, StagedAuthSnapshot};
pub use registry::RegistryCredentials;

#[cfg(test)]
mod tests;
