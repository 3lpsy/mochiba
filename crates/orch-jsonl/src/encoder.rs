use serde::Serialize;

use crate::FrameError;

pub fn encode_json_line<T: Serialize>(
    value: &T,
    max_line_bytes: usize,
) -> Result<Vec<u8>, FrameError> {
    let mut encoded = serde_json::to_vec(value)?;
    if encoded.len() > max_line_bytes {
        return Err(FrameError::TooLarge {
            limit: max_line_bytes,
        });
    }
    encoded.push(b'\n');
    Ok(encoded)
}
