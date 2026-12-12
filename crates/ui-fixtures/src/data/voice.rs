use gatehouse_wire::VoiceCapabilities;

/// Default browser-fallback voice capabilities with hands-free conversation enabled.
pub fn voice_capabilities() -> VoiceCapabilities {
    VoiceCapabilities {
        server_transcription: false,
        server_tts: false,
        tts_voices: Vec::new(),
        default_tts_voice: None,
        conversation_mode: true,
    }
}

/// Full server STT + TTS voice capabilities for coverage scenarios.
pub fn voice_capabilities_server() -> VoiceCapabilities {
    VoiceCapabilities {
        server_transcription: true,
        server_tts: true,
        tts_voices: vec!["af_heart".into(), "af_bella".into(), "am_adam".into()],
        default_tts_voice: Some("af_heart".into()),
        conversation_mode: true,
    }
}
