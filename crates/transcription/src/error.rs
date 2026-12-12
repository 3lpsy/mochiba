#[derive(Debug, thiserror::Error)]
pub enum TranscriptionError {
    #[error("invalid transcription configuration")]
    Configuration,
    #[error("unsupported or oversized recording")]
    Recording,
    #[error("speech service unavailable")]
    Service,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, thiserror::Error)]
pub enum SpeechError {
    #[error("invalid speech synthesis configuration")]
    Configuration,
    #[error("invalid speech synthesis input")]
    Input,
    #[error("speech synthesis service unavailable")]
    Service,
}
