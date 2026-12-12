#[cfg(not(target_arch = "wasm32"))]
mod native;
mod url;
#[cfg(target_arch = "wasm32")]
mod web;

#[cfg(not(target_arch = "wasm32"))]
pub use native::HttpTransport;
#[cfg(target_arch = "wasm32")]
pub use web::HttpTransport;
