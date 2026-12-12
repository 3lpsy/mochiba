use super::prefetch::PrefetchCache;
use super::state::ConversationMachine;
use super::tts_effects::{prefetch_chunk, speak_chunk};
use super::types::{ConversationEffect, ConversationEvent, VoiceSubmitRequest};
use crate::audio::{AudioEngine, AudioEngineConfig, AudioEvent, is_conversation_available};
use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::VoiceCapabilities;
use mochiba_webui_provider_workbench::VoicePreferences;
use std::cell::RefCell;
use std::rc::Rc;

pub(super) struct EffectContext<'a> {
    pub client: &'a Client,
    pub caps: &'a VoiceCapabilities,
    pub prefs: Signal<VoicePreferences>,
    pub machine: &'a Rc<RefCell<ConversationMachine>>,
    pub engine: &'a Rc<RefCell<Option<AudioEngine>>>,
    pub prefetch: &'a Rc<RefCell<PrefetchCache>>,
    pub ui_level: Signal<f32>,
    pub sender: Coroutine<ConversationEvent>,
    pub on_submit: EventHandler<VoiceSubmitRequest>,
    pub on_close: EventHandler<()>,
}

pub(super) fn run_effect(effect: ConversationEffect, ctx: &EffectContext<'_>) {
    match effect {
        ConversationEffect::StartAudio => start_audio(ctx),
        ConversationEffect::StopAudio => {
            ctx.prefetch.borrow_mut().clear();
            ctx.engine.borrow_mut().take();
            let mut level = ctx.ui_level;
            level.set(0.0);
        }
        ConversationEffect::CancelCapture => {
            if let Some(eng) = ctx.engine.borrow().as_ref() {
                eng.cancel_capture();
            }
        }
        ConversationEffect::SetAudioMode(mode) => {
            if let Some(eng) = ctx.engine.borrow().as_ref() {
                eng.set_mode(mode);
            }
        }
        ConversationEffect::StartPushToTalkCapture => {
            if let Some(eng) = ctx.engine.borrow().as_ref() {
                eng.start_ptt();
            }
        }
        ConversationEffect::CommitPushToTalkCapture => {
            if let Some(eng) = ctx.engine.borrow().as_ref() {
                eng.commit_ptt();
            }
        }
        ConversationEffect::TranscribeClip { generation, clip } => {
            let client = ctx.client.clone();
            let tx = ctx.sender.tx();
            spawn(async move {
                let event = match client.transcribe_voice(clip).await {
                    Ok(res) => ConversationEvent::TranscriptReady {
                        generation,
                        text: res.text,
                    },
                    Err(_) => ConversationEvent::TranscribeFailed {
                        generation,
                        message: "Transcription failed. Retry when speech service is ready.".into(),
                    },
                };
                let _ = tx.unbounded_send(event);
            });
        }
        ConversationEffect::SubmitTurn {
            generation,
            turn_id,
            text,
        } => {
            let tx = ctx.sender.tx();
            ctx.on_submit.call(VoiceSubmitRequest {
                turn_id,
                text,
                respond: Box::new(move |result| {
                    let _ = tx
                        .unbounded_send(ConversationEvent::SubmissionResult { generation, result });
                }),
            });
        }
        ConversationEffect::SpeakChunk {
            playback_generation,
            index,
            text,
            ..
        } => speak_chunk(ctx, playback_generation, index, text),
        ConversationEffect::PrefetchChunk {
            playback_generation,
            index,
            text,
        } => prefetch_chunk(ctx, playback_generation, index, text),
        ConversationEffect::StopPlayback => {
            ctx.prefetch.borrow_mut().clear();
            if let Some(eng) = ctx.engine.borrow().as_ref() {
                eng.stop_playback();
            }
        }
    }
}

pub(super) fn build_audio_config(
    caps: &VoiceCapabilities,
    prefs: &VoicePreferences,
) -> AudioEngineConfig {
    AudioEngineConfig {
        server_stt: caps.server_transcription,
        server_tts: caps.server_tts,
        vad_threshold: prefs.vad_threshold,
        silence_timeout_ms: prefs.silence_timeout_ms,
        min_speech_ms: prefs.min_speech_ms,
        push_to_talk: prefs.push_to_talk,
        speed: prefs.speed,
        voice: prefs.voice.clone(),
    }
}

fn start_audio(ctx: &EffectContext<'_>) {
    // Drop any previous AudioEngine before creating a new one so its destroy() cannot clobber it.
    ctx.engine.borrow_mut().take();
    let tx = ctx.sender.tx();
    if !is_conversation_available(ctx.caps.server_transcription) {
        let _ = tx.unbounded_send(ConversationEvent::EngineError(
            "Voice conversation requires HTTPS (or localhost) and microphone support.".into(),
        ));
        return;
    }
    let cfg = build_audio_config(ctx.caps, &ctx.prefs.peek());
    let on_close = ctx.on_close;
    let ui_level = ctx.ui_level;
    let handle = AudioEngine::new(&cfg, move |event| match event {
        AudioEvent::Ready => {}
        AudioEvent::Level(v) => {
            let mut level = ui_level;
            level.set(v);
        }
        AudioEvent::KeyStop => {
            let _ = tx.unbounded_send(ConversationEvent::Stop);
            on_close.call(());
        }
        other => {
            if let Some(mapped) = map_audio_event(other) {
                let _ = tx.unbounded_send(mapped);
            }
        }
    });
    *ctx.engine.borrow_mut() = Some(handle);
}

fn map_audio_event(event: AudioEvent) -> Option<ConversationEvent> {
    Some(match event {
        AudioEvent::SpeechStarted => ConversationEvent::SpeechStarted,
        AudioEvent::SpeechDiscarded => ConversationEvent::SpeechDiscarded,
        AudioEvent::Interim(text) => ConversationEvent::InterimTranscript(text),
        AudioEvent::Transcript(text) => ConversationEvent::TranscriptReady {
            generation: 0,
            text,
        },
        AudioEvent::Clip(clip) => ConversationEvent::ClipReady(clip),
        AudioEvent::PlaybackEnded(generation) => ConversationEvent::PlaybackChunkFinished {
            playback_generation: generation,
        },
        AudioEvent::PlaybackError(generation, message) => ConversationEvent::PlaybackFailed {
            playback_generation: generation,
            message,
        },
        AudioEvent::BargeIn => ConversationEvent::BargeIn,
        AudioEvent::KeyInterrupt => ConversationEvent::Interrupt,
        AudioEvent::KeyPttDown => ConversationEvent::PushToTalkDown,
        AudioEvent::KeyPttUp => ConversationEvent::PushToTalkUp,
        AudioEvent::Error(msg) => ConversationEvent::EngineError(msg),
        AudioEvent::Ready | AudioEvent::Level(_) | AudioEvent::KeyStop => return None,
    })
}
