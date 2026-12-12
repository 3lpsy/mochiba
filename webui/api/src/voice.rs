use crate::{ApiError, Client};
use gatehouse_wire::{VoiceCapabilities, VoiceClip, VoiceSpeakRequest, VoiceTranscript};

/// Synthesized audio returned by `POST /api/v1/browser/voice/speak`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VoiceAudio {
    pub content_type: String,
    pub bytes: Vec<u8>,
}

impl Client {
    pub async fn voice_capabilities(&self) -> Result<VoiceCapabilities, ApiError> {
        self.get("/api/v1/browser/voice").await
    }

    pub async fn transcribe_voice(&self, clip: VoiceClip) -> Result<VoiceTranscript, ApiError> {
        self.post("/api/v1/browser/voice", &clip).await
    }

    pub async fn speak_voice(&self, request: &VoiceSpeakRequest) -> Result<VoiceAudio, ApiError> {
        let response = self
            .post_bytes("/api/v1/browser/voice/speak", request)
            .await?;
        let content_type = response
            .content_type
            .filter(|ct| !ct.trim().is_empty())
            .ok_or(ApiError::InvalidResponse)?;
        if response.body.is_empty() {
            return Err(ApiError::InvalidResponse);
        }
        Ok(VoiceAudio {
            content_type,
            bytes: response.body,
        })
    }
}
