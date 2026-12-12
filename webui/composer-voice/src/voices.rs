use serde::Deserialize;
use wasm_bindgen::{JsCast, prelude::*};

#[wasm_bindgen(module = "/src/audio_engine.js")]
extern "C" {
    type VoiceListHandle;

    #[wasm_bindgen(js_name = listBrowserVoices)]
    fn list_browser_voices_json() -> String;

    #[wasm_bindgen(js_name = subscribeBrowserVoices)]
    fn subscribe_browser_voices(callback: &js_sys::Function) -> VoiceListHandle;

    #[wasm_bindgen(method, js_name = destroy)]
    fn destroy_voice_list(this: &VoiceListHandle);
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
pub(crate) struct BrowserVoice {
    pub uri: String,
    pub name: String,
    pub lang: String,
}

/// Lists available browser `speechSynthesis` voices.
pub(crate) fn list_browser_voices() -> Vec<BrowserVoice> {
    serde_json::from_str(&list_browser_voices_json()).unwrap_or_default()
}

/// Subscribes to `speechSynthesis` `voiceschanged` events and cleans up on `Drop`.
pub(crate) struct BrowserVoicesSubscription {
    handle: VoiceListHandle,
    _callback: Closure<dyn Fn(String)>,
}

impl BrowserVoicesSubscription {
    pub(crate) fn new(on_change: impl Fn(Vec<BrowserVoice>) + 'static) -> Self {
        let callback = Closure::new(move |json: String| {
            let voices = serde_json::from_str(&json).unwrap_or_default();
            on_change(voices);
        });
        let handle = subscribe_browser_voices(callback.as_ref().unchecked_ref());
        Self {
            handle,
            _callback: callback,
        }
    }
}

impl Drop for BrowserVoicesSubscription {
    fn drop(&mut self) {
        self.handle.destroy_voice_list();
    }
}
