use serde::{Deserialize, Serialize};

use crate::ValidationErrors;
use crate::validation::{EnsureValid, ValidationBuilder};

pub const MAX_VOICE_BYTES: usize = 1024 * 1024;
pub const MAX_TRANSCRIPT_BYTES: usize = 32 * 1024;
pub const MAX_TTS_TEXT_CHARS: usize = 4096;
pub const MAX_TTS_TEXT_BYTES: usize = 16 * 1024;
pub const MAX_TTS_AUDIO_BYTES: usize = 8 * 1024 * 1024;
pub const MIN_TTS_SPEED: f32 = 0.25;
pub const MAX_TTS_SPEED: f32 = 4.0;
pub const MAX_TTS_VOICES: usize = 64;
pub const MAX_TTS_VOICE_LEN: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum VoiceFormat {
    Webm,
    Mp4,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct VoiceClip {
    pub format: VoiceFormat,
    pub audio_base64: String,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum VoiceSpeechFormat {
    #[default]
    Mp3,
    Opus,
    Wav,
    Webm,
}

impl VoiceSpeechFormat {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Mp3 => "mp3",
            Self::Opus => "opus",
            Self::Wav => "wav",
            Self::Webm => "webm",
        }
    }

    pub const fn default_mime(self) -> &'static str {
        match self {
            Self::Mp3 => "audio/mpeg",
            Self::Opus => "audio/opus",
            Self::Wav => "audio/wav",
            Self::Webm => "audio/webm",
        }
    }

    /// Parses a configured format string (case-insensitive, trimmed).
    pub fn parse_config(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "mp3" => Some(Self::Mp3),
            "opus" => Some(Self::Opus),
            "wav" => Some(Self::Wav),
            "webm" => Some(Self::Webm),
            _ => None,
        }
    }

    /// Checks whether an upstream MIME media type (ignoring parameters) is allowed for this format.
    pub fn is_allowed_mime(self, content_type: &str) -> bool {
        let media = content_type
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        match self {
            Self::Mp3 => matches!(media.as_str(), "audio/mpeg" | "audio/mp3"),
            Self::Opus => matches!(media.as_str(), "audio/opus" | "audio/ogg" | "audio/webm"),
            Self::Wav => matches!(
                media.as_str(),
                "audio/wav" | "audio/x-wav" | "audio/wave" | "audio/vnd.wave"
            ),
            Self::Webm => media == "audio/webm",
        }
    }
}

/// Validates a TTS voice identifier (1..=64 ASCII alphanumeric or `_ - . :`).
pub fn is_valid_voice_name(voice: &str) -> bool {
    !voice.is_empty()
        && voice.len() <= MAX_TTS_VOICE_LEN
        && voice
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':'))
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct VoiceSpeakRequest {
    pub text: String,
    #[serde(default)]
    pub voice: Option<String>,
    #[serde(default)]
    pub speed: Option<f32>,
    #[serde(default)]
    pub format: Option<VoiceSpeechFormat>,
}

impl EnsureValid for VoiceSpeakRequest {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut builder = ValidationBuilder::default();
        builder.require(
            !self.text.trim().is_empty(),
            "text",
            "required",
            "must not be empty",
        );
        builder.require(
            self.text.chars().count() <= MAX_TTS_TEXT_CHARS,
            "text",
            "too_long",
            "exceeds maximum character count",
        );
        builder.require(
            self.text.len() <= MAX_TTS_TEXT_BYTES,
            "text",
            "too_large",
            "exceeds maximum encoded size",
        );
        builder.require(
            !self
                .text
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')),
            "text",
            "invalid",
            "must not contain control characters",
        );
        if let Some(voice) = &self.voice {
            builder.require(
                is_valid_voice_name(voice),
                "voice",
                "invalid",
                "must be 1..=64 ASCII identifier characters",
            );
        }
        if let Some(speed) = self.speed {
            builder.require(
                speed.is_finite() && (MIN_TTS_SPEED..=MAX_TTS_SPEED).contains(&speed),
                "speed",
                "out_of_range",
                "must be finite and within 0.25..=4.0",
            );
        }
        builder.finish()
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
pub struct VoiceCapabilities {
    pub server_transcription: bool,
    #[serde(default)]
    pub server_tts: bool,
    #[serde(default)]
    pub tts_voices: Vec<String>,
    #[serde(default)]
    pub default_tts_voice: Option<String>,
    #[serde(default)]
    pub conversation_mode: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct VoiceTranscript {
    pub text: String,
}
