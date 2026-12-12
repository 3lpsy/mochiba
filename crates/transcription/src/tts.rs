use crate::SpeechError;
use crate::tts_config::SpeechConfig;
use crate::tts_token::read_bearer_header_async;
use futures_util::StreamExt;
use gatehouse_trace_context::{Operation, Unit, note_status, note_url};
use gatehouse_wire::{EnsureValid, MAX_TTS_AUDIO_BYTES, VoiceSpeakRequest, VoiceSpeechFormat};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};
use serde::Serialize;
use std::{path::PathBuf, time::Duration};

/// Synthesized audio bytes kept strictly in memory alongside a validated audio MIME type.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SynthesizedSpeech {
    pub content_type: &'static str,
    pub bytes: Vec<u8>,
}

/// OpenAI-compatible `/v1/audio/speech` TTS client with per-request rotated bearer tokens.
#[derive(Clone)]
pub struct SpeechSynthesizer {
    http: reqwest::Client,
    endpoint: url::Url,
    token_file: Option<PathBuf>,
    model: String,
    voices: Vec<String>,
    default_voice: String,
    format: VoiceSpeechFormat,
}

#[derive(Serialize)]
struct UpstreamSpeechBody<'a> {
    model: &'a str,
    input: &'a str,
    voice: &'a str,
    response_format: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    speed: Option<f32>,
}

impl SpeechSynthesizer {
    pub fn from_env() -> Result<Option<Self>, SpeechError> {
        SpeechConfig::from_env()?.map(Self::new).transpose()
    }

    pub fn new(config: SpeechConfig) -> Result<Self, SpeechError> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|_| SpeechError::Configuration)?;
        Ok(Self {
            http,
            endpoint: config.endpoint,
            token_file: config.token_file,
            model: config.model,
            voices: config.voices,
            default_voice: config.default_voice,
            format: config.format,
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

    /// Synthesizes validated speech input into bounded in-memory audio bytes.
    pub async fn synthesize(
        &self,
        request: VoiceSpeakRequest,
    ) -> Result<SynthesizedSpeech, SpeechError> {
        Unit::new(Operation::SpeechSynthesize)
            .with_model(&self.model)
            .run_result(self.synthesize_traced(request))
            .await
    }

    async fn synthesize_traced(
        &self,
        request: VoiceSpeakRequest,
    ) -> Result<SynthesizedSpeech, SpeechError> {
        request.ensure_valid().map_err(|_| SpeechError::Input)?;
        let voice = match request.voice.as_deref() {
            Some(requested) => {
                if !self.voices.iter().any(|allowed| allowed == requested) {
                    return Err(SpeechError::Input);
                }
                requested
            }
            None => self.default_voice.as_str(),
        };
        let format = request.format.unwrap_or(self.format);
        let body = UpstreamSpeechBody {
            model: &self.model,
            input: &request.text,
            voice,
            response_format: format.as_str(),
            speed: request.speed,
        };

        let mut builder = self.http.post(self.endpoint.clone()).json(&body);
        if let Some(path) = &self.token_file {
            let header = read_bearer_header_async(path).await?;
            builder = builder.header(AUTHORIZATION, header);
        }

        note_url(&self.endpoint);
        let response = builder.send().await.map_err(|_| SpeechError::Service)?;
        note_status(response.status().as_u16());
        if !response.status().is_success() {
            return Err(SpeechError::Service);
        }
        let raw_ct = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .ok_or(SpeechError::Service)?;
        let content_type = canonical_audio_mime(format, raw_ct).ok_or(SpeechError::Service)?;

        if response
            .content_length()
            .is_some_and(|len| len == 0 || len > MAX_TTS_AUDIO_BYTES as u64)
        {
            return Err(SpeechError::Service);
        }

        let mut bytes = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| SpeechError::Service)?;
            if chunk.len() > MAX_TTS_AUDIO_BYTES - bytes.len() {
                return Err(SpeechError::Service);
            }
            bytes.extend_from_slice(&chunk);
        }
        if bytes.is_empty() {
            return Err(SpeechError::Service);
        }
        Ok(SynthesizedSpeech {
            content_type,
            bytes,
        })
    }
}

fn canonical_audio_mime(format: VoiceSpeechFormat, content_type: &str) -> Option<&'static str> {
    if !format.is_allowed_mime(content_type) {
        return None;
    }
    let media = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match (format, media.as_str()) {
        (VoiceSpeechFormat::Mp3, "audio/mpeg" | "audio/mp3") => Some("audio/mpeg"),
        (VoiceSpeechFormat::Opus, "audio/opus") => Some("audio/opus"),
        (VoiceSpeechFormat::Opus, "audio/ogg") => Some("audio/ogg"),
        (VoiceSpeechFormat::Opus | VoiceSpeechFormat::Webm, "audio/webm") => Some("audio/webm"),
        (VoiceSpeechFormat::Wav, "audio/wav" | "audio/x-wav" | "audio/wave" | "audio/vnd.wave") => {
            Some("audio/wav")
        }
        _ => None,
    }
}
