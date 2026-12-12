use crate::SpeechError;
use crate::tts_token::validate_token_file_sync;
use crate::tts_validate::{parse_endpoint, parse_model, parse_voices};
use gatehouse_wire::VoiceSpeechFormat;
use std::{ffi::OsString, path::PathBuf};
use url::Url;

pub const DEFAULT_TTS_MODEL: &str = "tts-1";
pub const DEFAULT_TTS_VOICE: &str = "alloy";

/// Validated configuration for an OpenAI-compatible `/v1/audio/speech` TTS endpoint.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SpeechConfig {
    pub(crate) endpoint: Url,
    pub(crate) token_file: Option<PathBuf>,
    pub(crate) model: String,
    pub(crate) voices: Vec<String>,
    pub(crate) default_voice: String,
    pub(crate) format: VoiceSpeechFormat,
}

/// Unvalidated inputs used to construct a [`SpeechConfig`] from CLI flags or env vars.
#[derive(Clone, Debug, Default)]
pub struct SpeechConfigInput {
    pub url: Option<String>,
    pub allow_loopback: bool,
    pub token_file: Option<PathBuf>,
    pub model: Option<String>,
    pub default_voice: Option<String>,
    pub voices: Option<String>,
    pub format: Option<String>,
}

impl SpeechConfig {
    /// Loads TTS configuration from `GATEHOUSE_VOICE_TTS_*`, failing closed on partial settings.
    pub fn from_env() -> Result<Option<Self>, SpeechError> {
        Self::from_env_lookup(|key| std::env::var_os(key))
    }

    pub(crate) fn from_env_lookup(
        get: impl Fn(&str) -> Option<OsString>,
    ) -> Result<Option<Self>, SpeechError> {
        let url = get("GATEHOUSE_VOICE_TTS_URL");
        let allow_loopback = get("GATEHOUSE_VOICE_TTS_ALLOW_LOOPBACK");
        let token_file = get("GATEHOUSE_VOICE_TTS_TOKEN_FILE");
        let model = get("GATEHOUSE_VOICE_TTS_MODEL");
        let default_voice = get("GATEHOUSE_VOICE_TTS_DEFAULT_VOICE");
        let voices = get("GATEHOUSE_VOICE_TTS_VOICES");
        let format = get("GATEHOUSE_VOICE_TTS_FORMAT");

        let has_secondary = allow_loopback.is_some()
            || token_file.is_some()
            || model.is_some()
            || default_voice.is_some()
            || voices.is_some()
            || format.is_some();

        let Some(raw_url) = url else {
            return if has_secondary {
                Err(SpeechError::Configuration)
            } else {
                Ok(None)
            };
        };

        let input = SpeechConfigInput {
            url: Some(os_to_string(raw_url)?),
            allow_loopback: match allow_loopback {
                Some(raw) => parse_bool_env(&os_to_string(raw)?)?,
                None => false,
            },
            token_file: token_file.map(PathBuf::from),
            model: model.map(os_to_string).transpose()?,
            default_voice: default_voice.map(os_to_string).transpose()?,
            voices: voices.map(os_to_string).transpose()?,
            format: format.map(os_to_string).transpose()?,
        };
        Self::from_input(input)
    }

    /// Validates CLI or programmatic TTS inputs, returning `Ok(None)` when disabled.
    pub fn from_input(input: SpeechConfigInput) -> Result<Option<Self>, SpeechError> {
        let has_secondary = input.allow_loopback
            || input.token_file.is_some()
            || input.model.is_some()
            || input.default_voice.is_some()
            || input.voices.is_some()
            || input.format.is_some();
        let Some(raw_url) = input.url else {
            return if has_secondary {
                Err(SpeechError::Configuration)
            } else {
                Ok(None)
            };
        };
        Self::build(
            &raw_url,
            input.allow_loopback,
            input.token_file,
            input.model.as_deref(),
            input.default_voice.as_deref(),
            input.voices.as_deref(),
            input.format.as_deref(),
        )
        .map(Some)
    }

    pub fn build(
        raw_url: &str,
        allow_loopback: bool,
        token_file: Option<PathBuf>,
        model: Option<&str>,
        default_voice: Option<&str>,
        voices_csv: Option<&str>,
        format: Option<&str>,
    ) -> Result<Self, SpeechError> {
        let endpoint = parse_endpoint(raw_url, allow_loopback)?;
        let model = parse_model(model.unwrap_or(DEFAULT_TTS_MODEL))?;
        let (voices, default_voice) = parse_voices(voices_csv, default_voice)?;
        let format = match format {
            Some(raw) => VoiceSpeechFormat::parse_config(raw).ok_or(SpeechError::Configuration)?,
            None => VoiceSpeechFormat::Mp3,
        };
        if let Some(path) = &token_file {
            validate_token_file_sync(path)?;
        }
        Ok(Self {
            endpoint,
            token_file,
            model,
            voices,
            default_voice,
            format,
        })
    }

    pub fn voices(&self) -> &[String] {
        &self.voices
    }

    pub fn default_voice(&self) -> &str {
        &self.default_voice
    }

    pub const fn format(&self) -> VoiceSpeechFormat {
        self.format
    }
}

fn os_to_string(value: OsString) -> Result<String, SpeechError> {
    value.into_string().map_err(|_| SpeechError::Configuration)
}

fn parse_bool_env(value: &str) -> Result<bool, SpeechError> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        _ => Err(SpeechError::Configuration),
    }
}
