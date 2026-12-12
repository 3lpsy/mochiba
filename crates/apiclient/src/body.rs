use crate::ApiClientError;

/// Maximum response body accepted from the server (8 MiB).
pub const RESPONSE_LIMIT: usize = 8 * 1024 * 1024;

/// Accumulates response bytes and rejects a chunk before copying if it would pass [`RESPONSE_LIMIT`].
#[derive(Default)]
pub struct BoundedBody(Vec<u8>);

impl BoundedBody {
    /// Reserves space for `len` bytes and fills it via `copy`, rejecting writes past [`RESPONSE_LIMIT`].
    pub fn push(&mut self, len: usize, copy: impl FnOnce(&mut [u8])) -> Result<(), ApiClientError> {
        let start = self.0.len();
        if start.saturating_add(len) > RESPONSE_LIMIT {
            return Err(ApiClientError::Decode(
                "response body exceeded size limit".to_owned(),
            ));
        }
        self.0.resize(start + len, 0);
        copy(&mut self.0[start..]);
        Ok(())
    }

    /// Converts collected bytes to UTF-8, normalizing an empty 2xx body to `"null"` for unit JSON replies.
    pub fn finish(self) -> Result<String, ApiClientError> {
        if self.0.is_empty() {
            return Ok("null".to_owned());
        }
        String::from_utf8(self.0)
            .map_err(|_| ApiClientError::Decode("response body is not valid UTF-8".to_owned()))
    }

    /// Returns the raw collected bytes without UTF-8 validation.
    pub fn into_bytes(self) -> Vec<u8> {
        self.0
    }
}
