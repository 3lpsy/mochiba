# Composer voice

`mochiba-webui-composer-voice` provides both one-shot microphone dictation and hands-free voice conversation mode for the browser composer:

- `VoiceControl`: modal dictation control (`#composer-voice-dialog`) that records WebM/Opus or MP4 clips for a configured server STT endpoint or falls back to browser `SpeechRecognition`, appending the transcript to the current draft (or auto-sending when enabled in `VoicePreferences`).
- `VoiceConversationTrigger` and `VoiceConversationBar`: non-blocking docked bar (`#voice-conversation-bar`) with a pure-Rust turn-taking state machine (`conversation/state.rs`), Web Audio two-stage VAD (`audio_engine.js`), server `/api/v1/browser/voice/speak` chunked TTS playback with next-chunk prefetch and `speechSynthesis` fallback, voice and keyboard barge-in, push-to-talk mode, approval announcements, and a live settings popover.
- Deterministic teardown: `AudioEngine` releases all `MediaStreamTrack`s, closes `AudioContext`, aborts `SpeechRecognition`, and cancels `speechSynthesis` on `Drop`, `visibilitychange`, and `pagehide`.
