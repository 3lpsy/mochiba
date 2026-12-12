use crate::{EnsureValid, RequestId, ValidationErrors, validation::ValidationBuilder};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};

pub const MAX_IMAGE_BYTES: usize = 512 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImageAttachment {
    pub image_id: RequestId,
    pub media_type: String,
    pub data_base64: String,
}
impl EnsureValid for ImageAttachment {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut v = ValidationBuilder::default();
        v.merge(self.image_id.ensure_valid(), "image_id");
        v.require(
            matches!(
                self.media_type.as_str(),
                "image/png" | "image/jpeg" | "image/webp"
            ),
            "media_type",
            "unsupported",
            "PNG, JPEG or WebP required",
        );
        let valid = self.data_base64.len() <= MAX_IMAGE_BYTES.div_ceil(3) * 4
            && STANDARD
                .decode(&self.data_base64)
                .is_ok_and(|bytes| !bytes.is_empty() && bytes.len() <= MAX_IMAGE_BYTES);
        v.require(
            valid,
            "data_base64",
            "invalid",
            "bounded canonical base64 image required",
        );
        v.finish()
    }
}

#[cfg(test)]
mod tests;
