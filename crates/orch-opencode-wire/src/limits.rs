pub const MAX_HTTP_BODY_BYTES: usize = 1_048_576;
pub const MAX_SCHEMA_BODY_BYTES: usize = 1_048_576;
pub const MAX_SSE_EVENT_BYTES: usize = 524_288;
pub const MAX_SSE_BUFFER_BYTES: usize = MAX_SSE_EVENT_BYTES + 8_192;

pub(crate) const MAX_ID_BYTES: usize = 512;
pub(crate) const MAX_KIND_BYTES: usize = 256;
pub(crate) const MAX_SHORT_TEXT_BYTES: usize = 16_384;
pub(crate) const MAX_TEXT_BYTES: usize = 1_048_576;
pub(crate) const MAX_ITEMS: usize = 1_024;
