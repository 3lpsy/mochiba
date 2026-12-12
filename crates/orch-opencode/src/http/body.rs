use futures_util::StreamExt;
use orch_driver::DriverError;
use reqwest::Response;

use crate::error;

pub(super) async fn read_body(response: Response, limit: usize) -> Result<Vec<u8>, DriverError> {
    if response
        .content_length()
        .is_some_and(|length| length > limit as u64)
    {
        return Err(error::protocol(format!(
            "OpenCode response exceeded its {limit}-byte limit"
        )));
    }
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| error::http("response body"))?;
        if body.len().saturating_add(chunk.len()) > limit {
            return Err(error::protocol(format!(
                "OpenCode response exceeded its {limit}-byte limit"
            )));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}
