//! Encrypted managed credentials with current session and team authorization at redemption.
mod ai;
mod asset_delivery;
mod assets;
mod audit;
mod credential_row;
mod credentials;
mod crypto;
mod egress;
mod error;
mod external;
mod facts;
mod forge;
mod git;
mod lease_cleanup;
mod lease_revocation;
mod leases;
mod metadata;
mod model;
mod notifications;
mod profile_copy;
mod removal;
mod reseal;
mod seal;
mod ssh_key;
mod state;
mod teams;
mod usability;
mod validation;

pub use audit::{CredentialAuditQuery, DEFAULT_AUDIT_LIMIT, MAX_AUDIT_LIMIT};
pub use crypto::SealedEnvelope;
pub use error::VaultError;
pub use gatehouse_wire::{
    CredentialAuditAction, CredentialAuditPage, CredentialAuditRecord, CredentialAuditTargetKind,
};
pub use lease_cleanup::EXPIRED_LEASE_GRACE_SECONDS;
pub use model::{
    Access, CredentialMetadata, CredentialRecord, Delivery, LeaseRequest, Team, TeamRecord,
    UseGrant, ValueOrigin,
};
pub use reseal::ResealOutcome;
pub use state::{CredentialRevocationNotice, Vault};

#[cfg(test)]
mod tests;
