use gatehouse_wire::{EnsureValid, ProfileId};
use uuid::Uuid;

use crate::IdentityError;

const PREFIX: &str = "spiffe://gatehouse/orchestrators/";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MachineIdentity {
    pub orchestrator_id: Uuid,
    pub profile_id: ProfileId,
}

impl MachineIdentity {
    pub fn ensure_valid(&self) -> Result<(), IdentityError> {
        if self.orchestrator_id.get_version_num() != 7 {
            return Err(IdentityError::Invalid);
        }
        self.profile_id
            .ensure_valid()
            .map_err(|_| IdentityError::Invalid)
    }

    pub fn san_uri(&self) -> Result<String, IdentityError> {
        self.ensure_valid()?;
        Ok(format!(
            "{PREFIX}{}/profiles/{}",
            self.orchestrator_id, self.profile_id
        ))
    }

    pub(crate) fn from_san_uri(uri: &str) -> Result<Self, IdentityError> {
        let (orchestrator, profile) = uri
            .strip_prefix(PREFIX)
            .and_then(|rest| rest.split_once("/profiles/"))
            .ok_or(IdentityError::Unauthorized)?;
        let identity = Self {
            orchestrator_id: orchestrator.parse().map_err(|_| IdentityError::Invalid)?,
            profile_id: profile.parse().map_err(|_| IdentityError::Invalid)?,
        };
        if identity.san_uri()? != uri {
            return Err(IdentityError::Unauthorized);
        }
        Ok(identity)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedIdentity {
    pub binding: MachineIdentity,
    pub fingerprint_sha256: String,
    pub serial_hex: String,
    pub expires_at_unix_seconds: u64,
}
