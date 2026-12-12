use crate::TranscriptionError;
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::StreamExt;
use gatehouse_trace_context::{Operation, Unit, note_status, note_url};
use gatehouse_wire::{
    MAX_TRANSCRIPT_BYTES, MAX_VOICE_BYTES, VoiceClip, VoiceFormat, VoiceTranscript,
};
use reqwest::multipart::{Form, Part};

#[derive(Clone)]
pub struct Transcriber {
    pub(crate) http: reqwest::Client,
    pub(crate) endpoint: url::Url,
    pub(crate) model: String,
}

impl Transcriber {
    pub async fn transcribe(&self, clip: VoiceClip) -> Result<VoiceTranscript, TranscriptionError> {
        Unit::new(Operation::SpeechTranscribe)
            .with_model(&self.model)
            .run_result(self.transcribe_traced(clip))
            .await
    }

    async fn transcribe_traced(
        &self,
        clip: VoiceClip,
    ) -> Result<VoiceTranscript, TranscriptionError> {
        let part = audio_part(clip)?;
        let form = Form::new()
            .text("model", self.model.clone())
            .text("response_format", "json")
            .part("file", part);
        note_url(&self.endpoint);
        let response = self
            .http
            .post(self.endpoint.clone())
            .multipart(form)
            .send()
            .await
            .map_err(|_| TranscriptionError::Service)?;
        note_status(response.status().as_u16());
        let limit = 6 * MAX_TRANSCRIPT_BYTES + 1024;
        if !response.status().is_success()
            || response.content_length().is_some_and(|n| n > limit as u64)
        {
            return Err(TranscriptionError::Service);
        }
        let mut bytes = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| TranscriptionError::Service)?;
            if chunk.len() > limit - bytes.len() {
                return Err(TranscriptionError::Service);
            }
            bytes.extend_from_slice(&chunk);
        }
        let result: VoiceTranscript =
            serde_json::from_slice(&bytes).map_err(|_| TranscriptionError::Service)?;
        if result.text.len() > MAX_TRANSCRIPT_BYTES
            || result
                .text
                .chars()
                .any(|c| c.is_control() && !c.is_whitespace())
        {
            return Err(TranscriptionError::Service);
        }
        Ok(result)
    }
}

fn audio_part(clip: VoiceClip) -> Result<Part, TranscriptionError> {
    if clip.audio_base64.len() > MAX_VOICE_BYTES.div_ceil(3) * 4 {
        return Err(TranscriptionError::Recording);
    }
    let data = STANDARD
        .decode(clip.audio_base64)
        .map_err(|_| TranscriptionError::Recording)?;
    if data.len() > MAX_VOICE_BYTES {
        return Err(TranscriptionError::Recording);
    }
    let (name, mime) = match clip.format {
        VoiceFormat::Webm if data.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) => {
            ("recording.webm", "audio/webm")
        }
        VoiceFormat::Mp4 if data.get(4..8) == Some(b"ftyp") => ("recording.mp4", "audio/mp4"),
        _ => return Err(TranscriptionError::Recording),
    };
    Part::bytes(data)
        .file_name(name)
        .mime_str(mime)
        .map_err(|_| TranscriptionError::Recording)
}
