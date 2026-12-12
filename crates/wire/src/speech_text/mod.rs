mod blocks;
mod chunk;
mod inline;
mod sanitize;

pub use chunk::chunk_for_speech;
pub use sanitize::{
    DEFAULT_FIRST_SPEECH_CHUNK_CHARS, DEFAULT_SPEECH_CHUNK_CHARS, DEFAULT_SPEECH_MAX_TOTAL_CHARS,
    SpeechTextOptions, sanitize_for_speech,
};

#[cfg(test)]
mod tests;
