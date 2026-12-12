use super::*;

#[test]
fn stt_slots_enforce_one_per_user_and_four_global_and_release_on_drop() {
    let pool = Mutex::default();
    let actor_a = ActorId::new();
    let slot_a = Slot::acquire(&pool, actor_a, MAX_STT_PER_USER, MAX_STT_GLOBAL).unwrap();
    assert!(matches!(
        Slot::acquire(&pool, actor_a, MAX_STT_PER_USER, MAX_STT_GLOBAL),
        Err(ServerError::Conflict)
    ));

    let others: Vec<_> = (0..3)
        .map(|_| Slot::acquire(&pool, ActorId::new(), MAX_STT_PER_USER, MAX_STT_GLOBAL).unwrap())
        .collect();
    assert!(matches!(
        Slot::acquire(&pool, ActorId::new(), MAX_STT_PER_USER, MAX_STT_GLOBAL),
        Err(ServerError::Conflict)
    ));

    drop(slot_a);
    assert!(Slot::acquire(&pool, actor_a, MAX_STT_PER_USER, MAX_STT_GLOBAL).is_ok());
    drop(others);
}

#[test]
fn tts_slots_enforce_two_per_user_and_eight_global_independently() {
    let pool = Mutex::default();
    let actor = ActorId::new();
    let s1 = Slot::acquire(&pool, actor, MAX_TTS_PER_USER, MAX_TTS_GLOBAL).unwrap();
    let s2 = Slot::acquire(&pool, actor, MAX_TTS_PER_USER, MAX_TTS_GLOBAL).unwrap();
    assert!(matches!(
        Slot::acquire(&pool, actor, MAX_TTS_PER_USER, MAX_TTS_GLOBAL),
        Err(ServerError::Conflict)
    ));

    let mut other_slots = Vec::new();
    for _ in 0..3 {
        let other = ActorId::new();
        other_slots.push(Slot::acquire(&pool, other, MAX_TTS_PER_USER, MAX_TTS_GLOBAL).unwrap());
        other_slots.push(Slot::acquire(&pool, other, MAX_TTS_PER_USER, MAX_TTS_GLOBAL).unwrap());
    }
    // 2 + 6 = 8 global slots full.
    assert!(matches!(
        Slot::acquire(&pool, ActorId::new(), MAX_TTS_PER_USER, MAX_TTS_GLOBAL),
        Err(ServerError::Conflict)
    ));

    drop(s1);
    let s3 = Slot::acquire(&pool, actor, MAX_TTS_PER_USER, MAX_TTS_GLOBAL).unwrap();
    drop((s2, s3, other_slots));
    let state = pool.lock().unwrap();
    assert_eq!(state.total, 0);
    assert!(state.per_actor.is_empty());
}

#[test]
fn voice_service_capabilities_reflect_configured_services() {
    let default = VoiceService::default();
    let caps = default.capabilities();
    assert!(!caps.server_transcription);
    assert!(!caps.server_tts);
    assert_eq!(caps.tts_voices, Vec::<String>::new());
    assert_eq!(caps.default_tts_voice, None);
    assert!(caps.conversation_mode);

    let synth = SpeechSynthesizer::new(
        SpeechConfig::build(
            "https://tts.example/v1/audio/speech",
            false,
            None,
            Some("kokoro"),
            Some("af_heart"),
            Some("af_heart,am_adam"),
            Some("opus"),
        )
        .unwrap(),
    )
    .unwrap();
    let configured = VoiceService::new(None, Some(synth), false);
    let caps = configured.capabilities();
    assert!(!caps.server_transcription);
    assert!(caps.server_tts);
    assert_eq!(caps.tts_voices, vec!["af_heart", "am_adam"]);
    assert_eq!(caps.default_tts_voice.as_deref(), Some("af_heart"));
    assert!(!caps.conversation_mode);
}
