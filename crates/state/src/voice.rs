use crate::{Gatehouse, ServerError};
use gatehouse_wire::{
    ActorId, EnsureValid, VoiceCapabilities, VoiceClip, VoiceSpeakRequest, VoiceTranscript,
};
use mochiba_transcription::{
    SpeechConfig, SpeechError, SpeechSynthesizer, SynthesizedSpeech, Transcriber,
    TranscriptionError,
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

const MAX_STT_PER_USER: usize = 1;
const MAX_STT_GLOBAL: usize = 4;
const MAX_TTS_PER_USER: usize = 2;
const MAX_TTS_GLOBAL: usize = 8;

#[derive(Default)]
struct SlotPool {
    total: usize,
    per_actor: BTreeMap<ActorId, usize>,
}

/// Manages bounded in-memory STT and TTS requests with separate per-user and global slots.
#[derive(Clone)]
pub struct VoiceService {
    transcriber: Option<Transcriber>,
    synthesizer: Option<SpeechSynthesizer>,
    is_conversation_mode_enabled: bool,
    stt_active: Arc<Mutex<SlotPool>>,
    tts_active: Arc<Mutex<SlotPool>>,
}

impl Default for VoiceService {
    fn default() -> Self {
        Self::new(None, None, true)
    }
}

impl Gatehouse {
    /// Configures STT, TTS, and conversation mode from process environment variables.
    pub fn with_voice_env(mut self) -> Result<Self, ServerError> {
        let transcriber = Transcriber::from_env().map_err(|_| ServerError::Invalid)?;
        let synthesizer = SpeechSynthesizer::from_env().map_err(|_| ServerError::Invalid)?;
        let is_conversation_mode_enabled = parse_conversation_mode_env()?;
        self.voice = VoiceService::new(transcriber, synthesizer, is_conversation_mode_enabled);
        Ok(self)
    }

    /// Configures STT from env while applying explicit CLI/server TTS and conversation settings.
    pub fn with_voice_config(
        mut self,
        tts: Option<&SpeechConfig>,
        is_conversation_mode_enabled: bool,
    ) -> Result<Self, ServerError> {
        let transcriber = Transcriber::from_env().map_err(|_| ServerError::Invalid)?;
        let synthesizer = tts
            .cloned()
            .map(SpeechSynthesizer::new)
            .transpose()
            .map_err(|_| ServerError::Invalid)?;
        self.voice = VoiceService::new(transcriber, synthesizer, is_conversation_mode_enabled);
        Ok(self)
    }

    #[must_use]
    pub fn with_voice_service(mut self, voice: VoiceService) -> Self {
        self.voice = voice;
        self
    }
}

impl VoiceService {
    pub fn new(
        transcriber: Option<Transcriber>,
        synthesizer: Option<SpeechSynthesizer>,
        is_conversation_mode_enabled: bool,
    ) -> Self {
        Self {
            transcriber,
            synthesizer,
            is_conversation_mode_enabled,
            stt_active: Arc::default(),
            tts_active: Arc::default(),
        }
    }

    pub fn capabilities(&self) -> VoiceCapabilities {
        VoiceCapabilities {
            server_transcription: self.transcriber.is_some(),
            server_tts: self.synthesizer.is_some(),
            tts_voices: self
                .synthesizer
                .as_ref()
                .map(|s| s.voices().to_vec())
                .unwrap_or_default(),
            default_tts_voice: self
                .synthesizer
                .as_ref()
                .map(|s| s.default_voice().to_owned()),
            conversation_mode: self.is_conversation_mode_enabled,
        }
    }

    pub async fn transcribe(
        &self,
        actor: ActorId,
        clip: VoiceClip,
    ) -> Result<VoiceTranscript, ServerError> {
        let transcriber = self.transcriber.as_ref().ok_or(ServerError::NotFound)?;
        let _slot = Slot::acquire(&self.stt_active, actor, MAX_STT_PER_USER, MAX_STT_GLOBAL)?;
        transcriber.transcribe(clip).await.map_err(|err| match err {
            TranscriptionError::Recording => ServerError::Invalid,
            _ => ServerError::Unavailable,
        })
    }

    pub async fn speak(
        &self,
        actor: ActorId,
        request: VoiceSpeakRequest,
    ) -> Result<SynthesizedSpeech, ServerError> {
        let synthesizer = self.synthesizer.as_ref().ok_or(ServerError::NotFound)?;
        request.ensure_valid().map_err(|_| ServerError::Invalid)?;
        let _slot = Slot::acquire(&self.tts_active, actor, MAX_TTS_PER_USER, MAX_TTS_GLOBAL)?;
        synthesizer
            .synthesize(request)
            .await
            .map_err(|err| match err {
                SpeechError::Input => ServerError::Invalid,
                SpeechError::Configuration | SpeechError::Service => ServerError::Unavailable,
            })
    }
}

fn parse_conversation_mode_env() -> Result<bool, ServerError> {
    let Some(raw) = std::env::var_os("GATEHOUSE_VOICE_CONVERSATION_MODE") else {
        return Ok(true);
    };
    let text = raw.into_string().map_err(|_| ServerError::Invalid)?;
    match text.trim().to_ascii_lowercase().as_str() {
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        _ => Err(ServerError::Invalid),
    }
}

struct Slot<'a> {
    pool: &'a Mutex<SlotPool>,
    actor: ActorId,
}

impl<'a> Slot<'a> {
    fn acquire(
        pool: &'a Mutex<SlotPool>,
        actor: ActorId,
        max_per_user: usize,
        max_global: usize,
    ) -> Result<Self, ServerError> {
        let mut state = pool.lock().map_err(|_| ServerError::Unavailable)?;
        let user_count = state.per_actor.get(&actor).copied().unwrap_or(0);
        if state.total >= max_global || user_count >= max_per_user {
            return Err(ServerError::Conflict);
        }
        state.total += 1;
        state.per_actor.insert(actor, user_count + 1);
        Ok(Self { pool, actor })
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        let mut state = self
            .pool
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.total = state.total.saturating_sub(1);
        if let Some(count) = state.per_actor.get_mut(&self.actor) {
            if *count <= 1 {
                state.per_actor.remove(&self.actor);
            } else {
                *count -= 1;
            }
        }
    }
}

#[cfg(test)]
mod tests;
