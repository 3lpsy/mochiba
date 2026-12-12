use wasm_bindgen::prelude::*;
#[wasm_bindgen(module = "/src/rum.js")]
extern "C" {
    pub fn rum_start(config: JsValue, bundle_url: &str, options: JsValue);
    pub fn rum_set_user(id: &str);
    pub fn rum_clear_user();
    pub fn rum_report_error(
        kind: &str,
        target: &str,
        message: &str,
        fields: &str,
        file: &str,
        line: u32,
        column: u32,
    );
}
