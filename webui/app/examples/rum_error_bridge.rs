// CI-only callsites exercise the unchanged browser logging and RUM libraries.
#[cfg(target_arch = "wasm32")]
mod browser {
    use wasm_bindgen::prelude::*;

    #[wasm_bindgen]
    pub fn initialize() {
        gatehouse_webui_logging::init();
    }

    #[wasm_bindgen]
    pub fn accept_session(raw: &str) -> Result<(), JsValue> {
        if raw.len() > 65_536 {
            return Err(JsValue::from_str("bounded real browser session required"));
        }
        let session: serde_json::Value = serde_json::from_str(raw)
            .map_err(|_| JsValue::from_str("real browser session JSON required"))?;
        let product = option_env!("GATEHOUSE_BRIDGE_PRODUCT_REVISION")
            .or(option_env!("GATEHOUSE_SOURCE_REVISION"))
            .or(option_env!("FORGE_CI_SOURCE_REVISION"));
        if session["rum"]["source_revision"].as_str() != product
            || session["principal"]["actor_id"].as_str().is_none()
            || session["csrf_token"].as_str().is_none()
        {
            return Err(JsValue::from_str("real retained browser session required"));
        }
        gatehouse_webui_provider_rum::apply_session(&session);
        Ok(())
    }

    #[wasm_bindgen]
    pub fn warning() {
        gatehouse_webui_logging::warn!("private-rust-warning-canary");
    }

    #[wasm_bindgen]
    pub fn error() {
        gatehouse_webui_logging::error!(
            target: "gatehouse_rum_error_harness",
            error_kind = "server",
            http_status = 503,
            http_method = "POST",
            url = "/api/v1/sessions/7/commands?after=c1&token=private-rust-field-canary",
            server_error = "session 7 is busy",
            "POST /api/v1/sessions/7/commands failed with HTTP 503: session 7 is busy (password=private-rust-message-canary)"
        );
    }

    #[wasm_bindgen]
    pub fn revoke() {
        gatehouse_webui_provider_rum::clear_user();
    }
}
