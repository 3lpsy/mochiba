mod resolve;
mod verify;

pub use resolve::{LayerBlob, resolve_layers, resolve_layers_for_arch};
pub(crate) use verify::VerifyingReader;
