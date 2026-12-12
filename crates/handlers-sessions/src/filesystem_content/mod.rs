//! Streaming binary workspace content endpoint backed by `Stat` + `ReadChunk`.

mod chunks;
mod stream;

pub(crate) use stream::stream_content;
