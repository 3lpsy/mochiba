use super::prefetch::{ChunkLookup, PrefetchCache};
use super::state::ConversationMachine;
use super::types::{ConversationEffect, ConversationEvent, ConversationState};
use crate::audio::AudioMode;
use gatehouse_webui_api::VoiceAudio;
use gatehouse_wire::{VoiceClip, VoiceFormat};
use mochiba_webui_provider_workbench::{CompletedAssistantReply, VoiceTurnOutcome};

fn sample_clip() -> VoiceClip {
    VoiceClip {
        format: VoiceFormat::Webm,
        audio_base64: "AAAA".into(),
    }
}

#[test]
fn full_hands_free_round_trip_with_chunk_prefetch() {
    let mut m = ConversationMachine::new(false, true, true, 0);
    let effects = m.apply(ConversationEvent::Start);
    assert_eq!(m.state, ConversationState::Listening);
    assert_eq!(
        effects,
        vec![
            ConversationEffect::StartAudio,
            ConversationEffect::SetAudioMode(AudioMode::Listening),
        ]
    );

    m.apply(ConversationEvent::SpeechStarted);
    assert_eq!(m.state, ConversationState::CapturingSpeech);

    let effects = m.apply(ConversationEvent::ClipReady(sample_clip()));
    assert_eq!(m.state, ConversationState::Transcribing);
    let stt_gen = m.run_generation;
    assert_eq!(
        effects,
        vec![
            ConversationEffect::SetAudioMode(AudioMode::Paused),
            ConversationEffect::TranscribeClip {
                generation: stt_gen,
                clip: sample_clip(),
            },
        ]
    );

    let effects = m.apply(ConversationEvent::TranscriptReady {
        generation: stt_gen,
        text: "Explain the diff.".into(),
    });
    assert_eq!(m.state, ConversationState::Thinking);
    let submit_gen = m.run_generation;
    let turn_id = m.active_turn.expect("TurnId allocated synchronously");
    assert_eq!(
        effects,
        vec![
            ConversationEffect::SetAudioMode(AudioMode::Paused),
            ConversationEffect::SubmitTurn {
                generation: submit_gen,
                turn_id,
                text: "Explain the diff.".into(),
            },
        ]
    );

    m.apply(ConversationEvent::SubmissionResult {
        generation: submit_gen,
        result: Ok(turn_id),
    });
    assert_eq!(m.active_turn, Some(turn_id));

    let effects = m.apply(ConversationEvent::TurnOutcome(VoiceTurnOutcome::Completed(
        CompletedAssistantReply {
            turn_id,
            sequence: 10,
            is_success: true,
            text: "First short sentence.\n\nSecond paragraph sentence.".into(),
        },
    )));
    assert_eq!(m.state, ConversationState::Speaking);
    let play_gen = m.playback_generation;
    assert_eq!(m.status_line, "Speaking 1/2");
    assert_eq!(
        effects,
        vec![
            ConversationEffect::SetAudioMode(AudioMode::Speaking),
            ConversationEffect::SpeakChunk {
                playback_generation: play_gen,
                index: 0,
                total: 2,
                text: "First short sentence.".into(),
            },
            ConversationEffect::PrefetchChunk {
                playback_generation: play_gen,
                index: 1,
                text: "Second paragraph sentence.".into(),
            },
        ]
    );

    let effects = m.apply(ConversationEvent::PlaybackChunkFinished {
        playback_generation: play_gen,
    });
    assert_eq!(m.status_line, "Speaking 2/2");
    assert_eq!(
        effects,
        vec![ConversationEffect::SpeakChunk {
            playback_generation: play_gen,
            index: 1,
            total: 2,
            text: "Second paragraph sentence.".into(),
        }]
    );

    let effects = m.apply(ConversationEvent::PlaybackChunkFinished {
        playback_generation: play_gen,
    });
    assert_eq!(m.state, ConversationState::Listening);
    assert_eq!(
        effects,
        vec![ConversationEffect::SetAudioMode(AudioMode::Listening)]
    );
}

#[test]
fn short_cough_discard_and_capture_interrupt_cancel_recording() {
    let mut m = ConversationMachine::new(false, true, true, 0);
    m.apply(ConversationEvent::Start);
    m.apply(ConversationEvent::SpeechStarted);
    assert_eq!(m.state, ConversationState::CapturingSpeech);
    m.apply(ConversationEvent::SpeechDiscarded);
    assert_eq!(m.state, ConversationState::Listening);
    assert_eq!(m.status_line, "Listening");

    m.apply(ConversationEvent::SpeechStarted);
    let effects = m.apply(ConversationEvent::Interrupt);
    assert_eq!(m.state, ConversationState::Listening);
    assert_eq!(
        effects,
        vec![
            ConversationEffect::StopPlayback,
            ConversationEffect::CancelCapture,
            ConversationEffect::SetAudioMode(AudioMode::Listening),
        ]
    );
}

#[test]
fn empty_completed_turns_handle_success_and_failure() {
    let mut m = ConversationMachine::new(false, true, true, 0);
    m.apply(ConversationEvent::Start);
    m.apply(ConversationEvent::TranscriptReady {
        generation: 0,
        text: "Run tests".into(),
    });
    let turn1 = m.active_turn.unwrap();
    let gen1 = m.run_generation;
    m.apply(ConversationEvent::SubmissionResult {
        generation: gen1,
        result: Ok(turn1),
    });

    let effects = m.apply(ConversationEvent::TurnOutcome(VoiceTurnOutcome::Completed(
        CompletedAssistantReply {
            turn_id: turn1,
            sequence: 5,
            is_success: true,
            text: String::new(),
        },
    )));
    assert_eq!(m.state, ConversationState::Listening);
    assert_eq!(m.status_line, "Turn complete");
    assert_eq!(
        effects,
        vec![ConversationEffect::SetAudioMode(AudioMode::Listening)]
    );

    m.apply(ConversationEvent::TranscriptReady {
        generation: 0,
        text: "Run failing command".into(),
    });
    let turn2 = m.active_turn.unwrap();
    let gen2 = m.run_generation;
    m.apply(ConversationEvent::SubmissionResult {
        generation: gen2,
        result: Ok(turn2),
    });
    let effects = m.apply(ConversationEvent::TurnOutcome(VoiceTurnOutcome::Completed(
        CompletedAssistantReply {
            turn_id: turn2,
            sequence: 6,
            is_success: false,
            text: String::new(),
        },
    )));
    assert_eq!(m.state, ConversationState::Speaking);
    assert!(matches!(
        effects.get(1),
        Some(ConversationEffect::SpeakChunk { text, .. }) if text == "The turn failed."
    ));
}

#[test]
fn error_stops_audio_ignores_mute_and_recovers_only_via_retry() {
    let mut m = ConversationMachine::new(false, true, true, 0);
    m.apply(ConversationEvent::Start);
    m.apply(ConversationEvent::TranscriptReady {
        generation: 0,
        text: "Check status".into(),
    });
    let gen1 = m.run_generation;
    let err_effects = m.apply(ConversationEvent::SubmissionResult {
        generation: gen1,
        result: Err("Composer busy.".into()),
    });
    assert_eq!(m.state, ConversationState::Error("Composer busy.".into()));
    assert_eq!(
        err_effects,
        vec![
            ConversationEffect::StopPlayback,
            ConversationEffect::StopAudio,
        ]
    );

    // Toggling mute while in Error must be ignored so user cannot resume on a dead mic.
    let mute_in_error = m.apply(ConversationEvent::ToggleMute);
    assert_eq!(mute_in_error, Vec::<ConversationEffect>::new());
    assert_eq!(m.state, ConversationState::Error("Composer busy.".into()));

    let retry = m.apply(ConversationEvent::Retry);
    assert_eq!(m.state, ConversationState::Listening);
    assert!(retry.contains(&ConversationEffect::StartAudio));

    m.apply(ConversationEvent::TranscriptReady {
        generation: 0,
        text: "Check again".into(),
    });
    let turn = m.active_turn.unwrap();
    let gen2 = m.run_generation;
    m.apply(ConversationEvent::SubmissionResult {
        generation: gen2,
        result: Ok(turn),
    });
    let rejected = m.apply(ConversationEvent::TurnOutcome(VoiceTurnOutcome::Rejected {
        turn_id: turn,
        reason: "Worker offline.".into(),
    }));
    assert_eq!(m.state, ConversationState::Error("Worker offline.".into()));
    assert_eq!(
        rejected,
        vec![
            ConversationEffect::StopPlayback,
            ConversationEffect::StopAudio,
        ]
    );
}

#[test]
fn stale_completed_and_rejected_outcomes_are_ignored_while_new_submit_is_in_flight() {
    let mut m = ConversationMachine::new(false, true, true, 0);
    m.apply(ConversationEvent::Start);
    m.apply(ConversationEvent::TranscriptReady {
        generation: 0,
        text: "Abandoned question".into(),
    });
    let abandoned_turn = m.active_turn.unwrap();
    m.apply(ConversationEvent::Interrupt);
    assert_eq!(m.state, ConversationState::Listening);

    // Start a brand-new turn; SubmitTurn is still in flight (no SubmissionResult yet).
    m.apply(ConversationEvent::TranscriptReady {
        generation: 0,
        text: "Fresh question".into(),
    });
    let fresh_turn = m.active_turn.unwrap();
    assert_ne!(fresh_turn, abandoned_turn);

    // Late completion from abandoned_turn must NOT be spoken as fresh_turn's reply.
    let stale_completed = m.apply(ConversationEvent::TurnOutcome(VoiceTurnOutcome::Completed(
        CompletedAssistantReply {
            turn_id: abandoned_turn,
            sequence: 99,
            is_success: true,
            text: "Stale abandoned reply.".into(),
        },
    )));
    assert_eq!(stale_completed, Vec::<ConversationEffect>::new());
    assert_eq!(m.state, ConversationState::Thinking);

    // Stale Rejected outcome from a prior turn must NOT abort fresh_turn.
    let stale_rejected = m.apply(ConversationEvent::TurnOutcome(VoiceTurnOutcome::Rejected {
        turn_id: abandoned_turn,
        reason: "Old rejection".into(),
    }));
    assert_eq!(stale_rejected, Vec::<ConversationEffect>::new());
    assert_eq!(m.state, ConversationState::Thinking);

    // Only fresh_turn's own completion advances to Speaking.
    let ok = m.apply(ConversationEvent::TurnOutcome(VoiceTurnOutcome::Completed(
        CompletedAssistantReply {
            turn_id: fresh_turn,
            sequence: 100,
            is_success: true,
            text: "Fresh reply.".into(),
        },
    )));
    assert_eq!(m.state, ConversationState::Speaking);
    assert!(matches!(
        ok.get(1),
        Some(ConversationEffect::SpeakChunk { text, .. }) if text == "Fresh reply."
    ));
}

#[test]
fn interrupt_and_barge_in_invalidate_stale_generations() {
    let mut m = ConversationMachine::new(false, true, true, 0);
    m.apply(ConversationEvent::Start);
    m.apply(ConversationEvent::TranscriptReady {
        generation: 0,
        text: "Another question".into(),
    });
    let turn2 = m.active_turn.unwrap();
    let gen2 = m.run_generation;
    m.apply(ConversationEvent::SubmissionResult {
        generation: gen2,
        result: Ok(turn2),
    });
    m.apply(ConversationEvent::TurnOutcome(VoiceTurnOutcome::Completed(
        CompletedAssistantReply {
            turn_id: turn2,
            sequence: 12,
            is_success: true,
            text: "First chunk.\n\nSecond chunk.".into(),
        },
    )));
    assert_eq!(m.state, ConversationState::Speaking);
    let old_play_gen = m.playback_generation;

    let barge = m.apply(ConversationEvent::BargeIn);
    assert_eq!(m.state, ConversationState::Listening);
    assert_eq!(
        barge,
        vec![
            ConversationEffect::StopPlayback,
            ConversationEffect::CancelCapture,
            ConversationEffect::SetAudioMode(AudioMode::Listening),
        ]
    );
    let stale_done = m.apply(ConversationEvent::PlaybackChunkFinished {
        playback_generation: old_play_gen,
    });
    assert_eq!(stale_done, Vec::<ConversationEffect>::new());
    assert_eq!(m.state, ConversationState::Listening);
}

#[test]
fn approval_pending_announces_cue_and_returns_to_thinking() {
    let mut m = ConversationMachine::new(false, true, true, 0);
    m.apply(ConversationEvent::Start);
    m.apply(ConversationEvent::TranscriptReady {
        generation: 0,
        text: "Run migration".into(),
    });
    let turn = m.active_turn.unwrap();
    let submit_gen = m.run_generation;
    m.apply(ConversationEvent::SubmissionResult {
        generation: submit_gen,
        result: Ok(turn),
    });

    let effects = m.apply(ConversationEvent::ApprovalPending {
        request_key: "req-1".into(),
    });
    assert_eq!(m.state, ConversationState::Speaking);
    let play_gen = m.playback_generation;
    assert!(matches!(
        effects.get(1),
        Some(ConversationEffect::SpeakChunk { text, .. }) if text == "Approval needed on screen."
    ));

    let effects = m.apply(ConversationEvent::PlaybackChunkFinished {
        playback_generation: play_gen,
    });
    assert_eq!(m.state, ConversationState::Thinking);
    assert_eq!(m.active_turn, Some(turn));
    assert_eq!(
        effects,
        vec![ConversationEffect::SetAudioMode(AudioMode::Paused)]
    );
}

#[test]
fn mute_ptt_and_stop_transitions() {
    let mut m = ConversationMachine::new(true, true, true, 0);
    let start = m.apply(ConversationEvent::Start);
    assert_eq!(
        start,
        vec![
            ConversationEffect::StartAudio,
            ConversationEffect::SetAudioMode(AudioMode::PushToTalkIdle),
        ]
    );

    let down = m.apply(ConversationEvent::PushToTalkDown);
    assert_eq!(m.state, ConversationState::CapturingSpeech);
    assert_eq!(down, vec![ConversationEffect::StartPushToTalkCapture]);

    let up = m.apply(ConversationEvent::PushToTalkUp);
    assert_eq!(up, vec![ConversationEffect::CommitPushToTalkCapture]);

    let mute = m.apply(ConversationEvent::ToggleMute);
    assert_eq!(m.state, ConversationState::Muted);
    assert!(mute.contains(&ConversationEffect::SetAudioMode(AudioMode::Muted)));

    let unmute = m.apply(ConversationEvent::ToggleMute);
    assert_eq!(m.state, ConversationState::Listening);
    assert_eq!(
        unmute,
        vec![ConversationEffect::SetAudioMode(AudioMode::PushToTalkIdle)]
    );

    let stop = m.apply(ConversationEvent::Stop);
    assert_eq!(m.state, ConversationState::Idle);
    assert_eq!(
        stop,
        vec![
            ConversationEffect::StopPlayback,
            ConversationEffect::StopAudio,
        ]
    );
}

#[test]
fn prefetch_cache_coalesces_in_flight_requests_and_prunes_superseded_generations() {
    let mut cache = PrefetchCache::default();
    let audio = VoiceAudio {
        content_type: "audio/mpeg".into(),
        bytes: b"ID3-chunk-1".to_vec(),
    };

    // Prefetch reserves (gen=1, index=1); duplicate prefetch is ignored.
    assert!(cache.begin_prefetch(1, 1));
    assert!(!cache.begin_prefetch(1, 1));

    // SpeakChunk(1) joins the in-flight prefetch instead of starting a second HTTP fetch.
    let ChunkLookup::AwaitPending(rx) = cache.request_chunk(1, 1) else {
        panic!("expected AwaitPending when prefetch is already in flight");
    };
    cache.complete_fetch(1, 1, true, Ok(audio.clone()));
    assert_eq!(rx.try_take(), Some(Ok(audio.clone())));
    assert_eq!(cache.len(), 0);

    // Prefetch completing before SpeakChunk caches Ready audio; new generation prunes stale entries.
    assert!(cache.begin_prefetch(1, 2));
    cache.complete_fetch(1, 2, true, Ok(audio.clone()));
    assert_eq!(cache.len(), 1);
    assert!(cache.begin_prefetch(2, 0));
    assert_eq!(cache.len(), 1);
    cache.complete_fetch(2, 0, true, Ok(audio.clone()));
    match cache.request_chunk(2, 0) {
        ChunkLookup::Ready(hit) => assert_eq!(hit, audio),
        _ => panic!("expected Ready cache hit"),
    }
    assert_eq!(cache.len(), 0);
}
