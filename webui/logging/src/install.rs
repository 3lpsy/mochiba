/// Install the shared subscriber before Dioxus initializes its logging.
pub fn init() {
    #[cfg(target_arch = "wasm32")]
    crate::web::init();
}

/// Install from the root component after Dioxus initializes its debug panic handler.
pub fn ensure_panic_hook() {
    #[cfg(target_arch = "wasm32")]
    crate::web::ensure_panic_hook();
}
