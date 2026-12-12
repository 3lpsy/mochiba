# Mochiba transcription

In-memory speech-to-text (STT) and text-to-speech (TTS) clients for Gatehouse, plus re-exports of the shared pure-Rust speech text sanitizer and chunker from `gatehouse-wire`.

## Speech-to-text (`Transcriber`)

Forwards an authenticated user's short WebM or MP4 clip (up to 1 MiB) to an OpenAI-compatible `/v1/audio/transcriptions` endpoint (Whisper.cpp server, Faster-Whisper, Speaches, WhisperLiveKit) and returns a bounded transcript (up to 32 KiB).

- `MOCHIBA_TRANSCRIPTION_URL`: HTTPS endpoint URL (no credentials, query, or fragment).
- `MOCHIBA_TRANSCRIPTION_MODEL`: model identifier.
- `MOCHIBA_TRANSCRIPTION_TOKEN_FILE`: optional absolute path to a bearer token file.

## Text-to-speech (`SpeechSynthesizer`)

Synthesizes validated text (up to 4096 chars / 16 KiB) via an OpenAI-compatible `/v1/audio/speech` JSON endpoint (`{ model, input, voice, response_format, speed? }`) compatible with Kokoro-FastAPI, OpenedAI-Speech, Piper HTTP wrappers, Speaches, and Coqui/XTTS wrappers.

- `GATEHOUSE_VOICE_TTS_URL` / `--voice-tts-url`: HTTPS endpoint URL.
- `GATEHOUSE_VOICE_TTS_ALLOW_LOOPBACK` / `--voice-tts-allow-loopback`: allow plaintext `http://localhost`, `http://127.0.0.1`, or `http://[::1]` for local development (default `false`).
- `GATEHOUSE_VOICE_TTS_TOKEN_FILE` / `--voice-tts-token-file`: optional absolute path to a bearer token file re-read per request for secret rotation without restarts.
- `GATEHOUSE_VOICE_TTS_MODEL` / `--voice-tts-model`: upstream model identifier (default `tts-1`).
- `GATEHOUSE_VOICE_TTS_DEFAULT_VOICE` / `--voice-tts-default-voice`: default voice name (default `alloy`).
- `GATEHOUSE_VOICE_TTS_VOICES` / `--voice-tts-voices`: comma-separated closed voice allowlist (up to 64 voices).
- `GATEHOUSE_VOICE_TTS_FORMAT` / `--voice-tts-format`: default response format (`mp3`, `opus`, `wav`, or `webm`; default `mp3`).

## Privacy and limits

- Audio clips, transcripts, and synthesized audio stay strictly in memory and never touch disk or database storage.
- Redirects are disabled (`reqwest::redirect::Policy::none()`), upstream `Content-Type` headers are strictly allowlisted per audio format, and synthesized audio responses are capped at 8 MiB.
- Harness workers and execution sandboxes never receive audio streams or speech service credentials.
