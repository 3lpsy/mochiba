use super::model::{
    MAX_RUNTIME_LIMITATION_BYTES, MAX_RUNTIME_LIMITATIONS, NetworkAccess, RuntimeConstraints,
    RuntimeReport,
};
use crate::validation::ValidationBuilder;
use crate::{EnsureValid, ValidationErrors};

impl EnsureValid for RuntimeConstraints {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut check = ValidationBuilder::default();
        if let NetworkAccess::Policy { id, revision } = &self.network {
            check.text(id, "network.id", 128);
            check.require(
                id.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c)),
                "network.id",
                "invalid",
                "must be a policy identifier",
            );
            check.require(
                *revision > 0,
                "network.revision",
                "invalid",
                "must be positive",
            );
        }
        check.finish()
    }
}

impl EnsureValid for RuntimeReport {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut check = ValidationBuilder::default();
        check.require(
            self.limitations.len() <= MAX_RUNTIME_LIMITATIONS,
            "limitations",
            "too_many",
            "exceeds maximum number of runtime limitations",
        );
        for limitation in &self.limitations {
            check.text(limitation, "limitations", MAX_RUNTIME_LIMITATION_BYTES);
            check.require(
                !limitation.contains(['\0', '\r', '\n']),
                "limitations",
                "invalid",
                "must be a single line without control characters",
            );
        }
        check.finish()
    }
}
