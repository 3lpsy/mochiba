use gatehouse_webui_api::wire::{VoiceClip, VoiceFormat};
use wasm_bindgen::{JsCast, prelude::*};

#[wasm_bindgen(module = "/src/capture.js")]
extern "C" {
    type Recording;
    #[wasm_bindgen(js_name=isAvailable)]
    pub(super) fn is_available(server: bool) -> bool;
    fn start(server: bool, callback: &js_sys::Function) -> Recording;
    #[wasm_bindgen(method)]
    fn stop(this: &Recording);
    #[wasm_bindgen(method)]
    fn cancel(this: &Recording);
}

pub(super) enum SpeechEvent {
    Listening,
    Preview(String),
    Finishing,
    Text(String),
    Clip(VoiceClip),
    Error(&'static str),
}

pub(super) struct Capture {
    handle: Recording,
    _callback: Closure<dyn Fn(String, String)>,
}
impl Capture {
    pub(super) fn new(server: bool, handler: impl Fn(SpeechEvent) + 'static) -> Self {
        let callback = Closure::new(move |kind: String, value: String| {
            handler(match kind.as_str() {
                "listening" => SpeechEvent::Listening,
                "preview" => SpeechEvent::Preview(value),
                "finishing" => SpeechEvent::Finishing,
                "text" => SpeechEvent::Text(value),
                "webm" | "mp4" => SpeechEvent::Clip(VoiceClip {
                    audio_base64: value,
                    format: if kind == "webm" {
                        VoiceFormat::Webm
                    } else {
                        VoiceFormat::Mp4
                    },
                }),
                _ => SpeechEvent::Error(match value.as_str() {
                    "denied" => {
                        "Microphone access was denied. Allow it in your browser settings and try again."
                    }
                    "microphone" => {
                        "No microphone is available. Check the selected input and try again."
                    }
                    "empty" => "No speech was detected. Try again.",
                    "large" => "The recording is too large. Try a shorter message.",
                    "hidden" => "Dictation stopped when you left the page. Start again to record.",
                    _ => "Speech recognition failed. Try again or use keyboard dictation.",
                }),
            });
        });
        let handle = start(server, callback.as_ref().unchecked_ref());
        Self {
            handle,
            _callback: callback,
        }
    }
    pub(super) fn stop(&self) {
        self.handle.stop();
    }
}
impl Drop for Capture {
    fn drop(&mut self) {
        self.handle.cancel();
    }
}
