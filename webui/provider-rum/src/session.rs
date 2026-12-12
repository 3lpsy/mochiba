use serde_json::Value;

#[cfg(target_arch = "wasm32")]
use crate::web;

/// Adopt only the session accepted by the existing auth generation guard, including unchanged successful polls.
pub fn apply_session(session: &Value) {
    #[cfg(target_arch = "wasm32")]
    {
        let user = session["principal"]["actor_id"]
            .as_str()
            .zip(session["csrf_token"].as_str())
            .filter(|_| session["rum"].is_object());
        if let Some((user, _)) = user {
            web::rum_set_user(user);
            start(&session["rum"]);
        } else {
            clear_user();
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = session;
}

#[cfg(target_arch = "wasm32")]
fn start(rum: &Value) {
    let revision = option_env!("GATEHOUSE_SOURCE_REVISION")
        .or(option_env!("FORGE_CI_SOURCE_REVISION"))
        .filter(|value| value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit()));
    let options = serde_json::json!({"hash_routes":false,"long_lived":[],"trace_paths":["/api/v1/"],"error_paths":["/api/v1/sessions/*","/api/v1/sessions/*/commands","/api/v1/sessions/*/filesystem","/api/v1/catalog/sessions","/api/v1/catalog/profiles"],"source_revision":revision});
    if let (Ok(config), Ok(options)) = (
        js_sys::JSON::parse(&rum.to_string()),
        js_sys::JSON::parse(&options.to_string()),
    ) {
        web::rum_start(config, "/assets/vendor/openobserve-rum.js", options);
    }
}

/// Deny future collection before an account/session transition; buffered data cannot be recalled.
pub fn clear_user() {
    #[cfg(target_arch = "wasm32")]
    web::rum_clear_user();
}
