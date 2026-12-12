//! OIDC authorization-code login with PKCE and verified ID tokens.
mod ca;
mod failure;
mod finish;
mod model;
mod provider;
mod refusal;
mod transport;

pub use failure::ProviderFailure;
pub use model::{Authorization, Config, ExternalIdentity, OidcError, PendingAuthorization};
pub use provider::OidcProvider;
pub use refusal::{ExchangeFailure, IdTokenRejection, Refusal};

#[cfg(test)]
mod tests;
