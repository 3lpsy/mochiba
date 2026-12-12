use gatehouse_webui_api::wire::{VoiceClip, VoiceFormat};
use serde::Serialize;
use wasm_bindgen::{JsCast, prelude::*};

#[wasm_bindgen(module = "/src/audio_engine.js")]
extern "C" {
    type AudioEngineHandle;

    #[wasm_bindgen(js_name = isConversationAvailable)]
    pub(crate) fn is_conversation_available(server_stt: bool) -> bool;

    #[wasm_bindgen(js_name = isBrowserTtsAvailable)]
    pub(crate) fn is_browser_tts_available() -> bool;

    #[wasm_bindgen(js_name = createEngine)]
    fn create_engine(config_json: &str, callback: &js_sys::Function) -> AudioEngineHandle;

    #[wasm_bindgen(method, js_name = updateConfig)]
    fn update_config(this: &AudioEngineHandle, config_json: &str);

    #[wasm_bindgen(method, js_name = cancelCapture)]
    fn cancel_capture(this: &AudioEngineHandle);

    #[wasm_bindgen(method, js_name = setMode)]
    fn set_mode(this: &AudioEngineHandle, mode: &str);

    #[wasm_bindgen(method, js_name = startPtt)]
    fn start_ptt(this: &AudioEngineHandle);

    #[wasm_bindgen(method, js_name = commitPtt)]
    fn commit_ptt(this: &AudioEngineHandle);

    #[wasm_bindgen(method, js_name = playAudioBytes)]
    fn play_audio_bytes(
        this: &AudioEngineHandle,
        playback_gen: &str,
        mime_type: &str,
        bytes: &js_sys::Uint8Array,
    );

    #[wasm_bindgen(method, js_name = speakBrowser)]
    fn speak_browser(
        this: &AudioEngineHandle,
        playback_gen: &str,
        text: &str,
        voice_uri: &str,
        speed: f32,
    );

    #[wasm_bindgen(method, js_name = stopPlayback)]
    fn stop_playback(this: &AudioEngineHandle);

    #[wasm_bindgen(method)]
    fn destroy(this: &AudioEngineHandle);
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AudioEngineConfig {
    pub server_stt: bool,
    pub server_tts: bool,
    pub vad_threshold: f32,
    pub silence_timeout_ms: u32,
    pub min_speech_ms: u32,
    pub push_to_talk: bool,
    pub speed: f32,
    pub voice: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AudioMode {
    Listening,
    PushToTalkIdle,
    Paused,
    Speaking,
    Muted,
}

impl AudioMode {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Listening => "listening",
            Self::PushToTalkIdle => "ptt_idle",
            Self::Paused => "paused",
            Self::Speaking => "speaking",
            Self::Muted => "muted",
        }
    }
}

pub(crate) enum AudioEvent {
    Ready,
    Level(f32),
    SpeechStarted,
    SpeechDiscarded,
    Interim(String),
    Transcript(String),
    Clip(VoiceClip),
    PlaybackEnded(u64),
    PlaybackError(u64, String),
    BargeIn,
    KeyInterrupt,
    KeyPttDown,
    KeyPttUp,
    KeyStop,
    Error(String),
}

/// Owned handle to the JS Web Audio / Speech engine; deterministically tears down on `Drop`.
pub(crate) struct AudioEngine {
    handle: AudioEngineHandle,
    _callback: Closure<dyn Fn(String, String)>,
}

impl AudioEngine {
    pub(crate) fn new(config: &AudioEngineConfig, handler: impl Fn(AudioEvent) + 'static) -> Self {
        let callback = Closure::new(move |kind: String, value: String| {
            if let Some(event) = decode_event(&kind, value) {
                handler(event);
            }
        });
        let json = serde_json::to_string(config).unwrap_or_else(|_| "{}".into());
        let handle = create_engine(&json, callback.as_ref().unchecked_ref());
        Self {
            handle,
            _callback: callback,
        }
    }

    pub(crate) fn update_config(&self, config: &AudioEngineConfig) {
        if let Ok(json) = serde_json::to_string(config) {
            self.handle.update_config(&json);
        }
    }

    pub(crate) fn cancel_capture(&self) {
        self.handle.cancel_capture();
    }

    pub(crate) fn set_mode(&self, mode: AudioMode) {
        self.handle.set_mode(mode.as_str());
    }

    pub(crate) fn start_ptt(&self) {
        self.handle.start_ptt();
    }

    pub(crate) fn commit_ptt(&self) {
        self.handle.commit_ptt();
    }

    pub(crate) fn play_audio_bytes(&self, playback_gen: u64, mime_type: &str, bytes: &[u8]) {
        let array = js_sys::Uint8Array::from(bytes);
        self.handle
            .play_audio_bytes(&playback_gen.to_string(), mime_type, &array);
    }

    pub(crate) fn speak_browser(
        &self,
        playback_gen: u64,
        text: &str,
        voice_uri: Option<&str>,
        speed: f32,
    ) {
        self.handle.speak_browser(
            &playback_gen.to_string(),
            text,
            voice_uri.unwrap_or(""),
            speed,
        );
    }

    pub(crate) fn stop_playback(&self) {
        self.handle.stop_playback();
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        self.handle.destroy();
    }
}

fn decode_event(kind: &str, value: String) -> Option<AudioEvent> {
    match kind {
        "ready" => Some(AudioEvent::Ready),
        "level" => value.parse::<f32>().ok().map(AudioEvent::Level),
        "speech_started" => Some(AudioEvent::SpeechStarted),
        "speech_discarded" => Some(AudioEvent::SpeechDiscarded),
        "interim" => Some(AudioEvent::Interim(value)),
        "transcript" => Some(AudioEvent::Transcript(value)),
        "clip_webm" => Some(AudioEvent::Clip(VoiceClip {
            format: VoiceFormat::Webm,
            audio_base64: value,
        })),
        "clip_mp4" => Some(AudioEvent::Clip(VoiceClip {
            format: VoiceFormat::Mp4,
            audio_base64: value,
        })),
        "playback_ended" => value.parse::<u64>().ok().map(AudioEvent::PlaybackEnded),
        "playback_error" => {
            let (gen_str, msg) = value.split_once('|').unwrap_or(("0", &value));
            let playback_gen = gen_str.parse::<u64>().unwrap_or(0);
            Some(AudioEvent::PlaybackError(playback_gen, msg.to_owned()))
        }
        "barge_in" => Some(AudioEvent::BargeIn),
        "key_interrupt" => Some(AudioEvent::KeyInterrupt),
        "key_ptt_down" => Some(AudioEvent::KeyPttDown),
        "key_ptt_up" => Some(AudioEvent::KeyPttUp),
        "key_stop" => Some(AudioEvent::KeyStop),
        "error" => Some(AudioEvent::Error(error_message(&value).to_owned())),
        _ => None,
    }
}

fn error_message(code: &str) -> &'static str {
    match code {
        "denied" => "Microphone access was denied. Allow it in your browser settings and retry.",
        "microphone" => "No microphone is available. Check the selected input and retry.",
        "hidden" => "Voice conversation paused when you left the page. Retry to resume.",
        "unsupported" => "Voice conversation is unavailable in this browser context.",
        _ => "Voice capture failed. Retry to continue.",
    }
}
