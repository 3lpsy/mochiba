//! Bounded newline-delimited JSON framing shared by stdio harnesses.

mod decoder;
mod encoder;
mod error;

pub use decoder::LineDecoder;
pub use encoder::encode_json_line;
pub use error::FrameError;

#[cfg(test)]
mod tests;
