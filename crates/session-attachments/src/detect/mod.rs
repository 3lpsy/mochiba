//! Pure-Rust magic-byte sniffing and text/code attachment classification.

mod magic;
mod text;

pub use magic::{DetectedMedia, classify};
