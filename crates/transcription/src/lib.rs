mod client;
mod config;
mod error;
mod tts;
mod tts_config;
mod tts_token;
mod tts_validate;

pub use client::Transcriber;
pub use error::{SpeechError, TranscriptionError};
pub use gatehouse_wire::{
    DEFAULT_FIRST_SPEECH_CHUNK_CHARS, DEFAULT_SPEECH_CHUNK_CHARS, DEFAULT_SPEECH_MAX_TOTAL_CHARS,
    SpeechTextOptions, chunk_for_speech, sanitize_for_speech,
};
pub use tts::{SpeechSynthesizer, SynthesizedSpeech};
pub use tts_config::{DEFAULT_TTS_MODEL, DEFAULT_TTS_VOICE, SpeechConfig, SpeechConfigInput};

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tts_tests;
