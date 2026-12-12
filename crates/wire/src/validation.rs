use std::path::{Component, Path};

use crate::{ValidationErrors, Violation};

pub const MAX_TEXT_BYTES: usize = 1_048_576;
pub const MAX_OPAQUE_BYTES: usize = 1_048_576;

/// Structural validation implemented by every untrusted wire aggregate.
pub trait EnsureValid {
    fn ensure_valid(&self) -> Result<(), ValidationErrors>;
}

#[derive(Default)]
pub(crate) struct ValidationBuilder {
    violations: Vec<Violation>,
}

impl ValidationBuilder {
    pub(crate) fn require(&mut self, condition: bool, field: &str, code: &str, message: &str) {
        if !condition {
            self.violations.push(Violation::new(field, code, message));
        }
    }

    pub(crate) fn text(&mut self, value: &str, field: &str, max_bytes: usize) {
        self.require(
            !value.trim().is_empty(),
            field,
            "required",
            "must not be empty",
        );
        self.bounded_text(value, field, max_bytes);
    }

    pub(crate) fn bounded_text(&mut self, value: &str, field: &str, max_bytes: usize) {
        self.require(
            value.len() <= max_bytes,
            field,
            "too_large",
            "exceeds the maximum encoded size",
        );
        self.require(
            !value.contains('\0'),
            field,
            "invalid",
            "must not contain a NUL byte",
        );
    }

    pub(crate) fn relative_path(&mut self, value: &str, field: &str) {
        self.text(value, field, 4_096);
        let path = Path::new(value);
        self.require(
            !path.is_absolute(),
            field,
            "absolute_path",
            "must be a relative path",
        );
        let is_safe = path.components().all(|component| {
            matches!(component, Component::Normal(_))
                && component
                    .as_os_str()
                    .to_str()
                    .is_some_and(|part| part != ".")
        });
        self.require(
            is_safe,
            field,
            "path_traversal",
            "must contain only normal UTF-8 path components",
        );
    }

    pub(crate) fn merge(&mut self, result: Result<(), ValidationErrors>, prefix: &str) {
        if let Err(errors) = result {
            self.violations
                .extend(errors.violations().iter().cloned().map(|mut violation| {
                    violation.field = format!("{prefix}.{}", violation.field);
                    violation
                }));
        }
    }

    pub(crate) fn finish(self) -> Result<(), ValidationErrors> {
        if self.violations.is_empty() {
            Ok(())
        } else {
            Err(ValidationErrors::from_violations(self.violations))
        }
    }
}
