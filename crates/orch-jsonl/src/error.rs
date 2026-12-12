use thiserror::Error;

#[derive(Debug, Error)]
pub enum FrameError {
    #[error("JSON line exceeds the configured {limit}-byte limit")]
    TooLarge { limit: usize },
    #[error("stream ended with an incomplete JSON line")]
    Incomplete,
    #[error("could not encode JSON line: {0}")]
    Encode(#[from] serde_json::Error),
}
