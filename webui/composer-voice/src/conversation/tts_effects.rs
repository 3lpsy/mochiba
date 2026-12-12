use super::effects::EffectContext;
use super::prefetch::{ChunkFuture, ChunkLookup};
use super::types::ConversationEvent;
use dioxus::prelude::*;
use gatehouse_wire::{VoiceCapabilities, VoiceSpeakRequest, is_valid_voice_name};
use mochiba_webui_provider_workbench::VoicePreferences;

pub(super) fn speak_chunk(ctx: &EffectContext<'_>, playback_gen: u64, index: usize, text: String) {
    let current = ctx.prefs.peek().clone();
    if !ctx.caps.server_tts {
        if let Some(eng) = ctx.engine.borrow().as_ref() {
            eng.speak_browser(playback_gen, &text, current.voice.as_deref(), current.speed);
        }
        return;
    }
    match ctx.prefetch.borrow_mut().request_chunk(playback_gen, index) {
        ChunkLookup::Ready(cached) => {
            if let Some(eng) = ctx.engine.borrow().as_ref() {
                eng.play_audio_bytes(playback_gen, &cached.content_type, &cached.bytes);
            }
        }
        ChunkLookup::AwaitPending(rx) => spawn_wait_for_audio(ctx, playback_gen, rx),
        ChunkLookup::FetchNow(rx) => {
            spawn_wait_for_audio(ctx, playback_gen, rx);
            spawn_tts_fetch(
                ctx,
                playback_gen,
                index,
                build_speak_request(ctx.caps, &current, text),
            );
        }
    }
}

pub(super) fn prefetch_chunk(
    ctx: &EffectContext<'_>,
    playback_gen: u64,
    index: usize,
    text: String,
) {
    if !ctx.caps.server_tts
        || !ctx
            .prefetch
            .borrow_mut()
            .begin_prefetch(playback_gen, index)
    {
        return;
    }
    let req = build_speak_request(ctx.caps, &ctx.prefs.peek(), text);
    spawn_tts_fetch(ctx, playback_gen, index, req);
}

fn spawn_tts_fetch(
    ctx: &EffectContext<'_>,
    playback_gen: u64,
    index: usize,
    req: VoiceSpeakRequest,
) {
    let client = ctx.client.clone();
    let machine = ctx.machine.clone();
    let prefetch = ctx.prefetch.clone();
    spawn(async move {
        let result = client.speak_voice(&req).await.map_err(|_| ());
        let is_current = machine.borrow().playback_generation == playback_gen;
        prefetch
            .borrow_mut()
            .complete_fetch(playback_gen, index, is_current, result);
    });
}

fn spawn_wait_for_audio(ctx: &EffectContext<'_>, playback_gen: u64, rx: ChunkFuture) {
    let machine = ctx.machine.clone();
    let engine = ctx.engine.clone();
    let tx = ctx.sender.tx();
    spawn(async move {
        match rx.await {
            Some(Ok(audio)) => {
                if machine.borrow().playback_generation == playback_gen
                    && let Some(eng) = engine.borrow().as_ref()
                {
                    eng.play_audio_bytes(playback_gen, &audio.content_type, &audio.bytes);
                }
            }
            Some(Err(())) => {
                let _ = tx.unbounded_send(ConversationEvent::PlaybackFailed {
                    playback_generation: playback_gen,
                    message: "Speech synthesis failed. Retry to continue.".into(),
                });
            }
            None => {}
        }
    });
}

fn build_speak_request(
    caps: &VoiceCapabilities,
    prefs: &VoicePreferences,
    text: String,
) -> VoiceSpeakRequest {
    let voice = prefs
        .voice
        .as_deref()
        .filter(|v| {
            is_valid_voice_name(v)
                && (caps.tts_voices.is_empty() || caps.tts_voices.iter().any(|c| c == v))
        })
        .map(str::to_owned)
        .or_else(|| caps.default_tts_voice.clone());
    VoiceSpeakRequest {
        text,
        voice,
        speed: Some(prefs.speed),
        format: None,
    }
}
