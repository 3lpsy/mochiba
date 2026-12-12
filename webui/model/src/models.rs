use gatehouse_wire::{HarnessKind, RequestId};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelChoice {
    pub id: String,
    pub label: String,
    pub harness: HarnessKind,
    pub supports_images: bool,
}
impl ModelChoice {
    pub fn is_compatible(&self, harness: HarnessKind, has_images: bool) -> bool {
        self.harness == harness
            && !self.id.trim().is_empty()
            && self.id.len() <= 256
            && !self.id.chars().any(char::is_control)
            && (!has_images || self.supports_images)
    }
}
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelSelection {
    pub active: Option<String>,
    pending: Option<(RequestId, String)>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ModelError {
    #[error("This model is incompatible or another change is pending.")]
    Unavailable,
    #[error("This acknowledgement is no longer current.")]
    Stale,
}
impl ModelSelection {
    pub fn pending(&self) -> Option<&str> {
        self.pending.as_ref().map(|(_, model)| model.as_str())
    }
    pub fn request(
        &mut self,
        id: RequestId,
        model: &ModelChoice,
        harness: HarnessKind,
        has_images: bool,
    ) -> Result<(), ModelError> {
        if self.pending.is_some() || !model.is_compatible(harness, has_images) {
            return Err(ModelError::Unavailable);
        }
        self.pending = Some((id, model.id.clone()));
        Ok(())
    }
    pub fn acknowledge(&mut self, id: RequestId, is_success: bool) -> Result<(), ModelError> {
        if self
            .pending
            .as_ref()
            .is_none_or(|(request, _)| *request != id)
        {
            return Err(ModelError::Stale);
        }
        let (_, model) = self.pending.take().expect("checked pending request");
        if is_success {
            self.active = Some(model);
        }
        Ok(())
    }
}
