use mochiba_transcription::SpeechConfig;

/// Voice synthesis and conversation mode settings passed into [`crate::ServerConfig`].
#[derive(Clone, Debug)]
pub struct VoiceServerConfig {
    pub tts: Option<SpeechConfig>,
    pub is_conversation_mode_enabled: bool,
}

impl Default for VoiceServerConfig {
    fn default() -> Self {
        Self {
            tts: None,
            is_conversation_mode_enabled: true,
        }
    }
}
