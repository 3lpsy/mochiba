//! Verified materialization of resolved harness assets.

mod error;
mod fetch;
mod materializer;
mod paths;

pub use error::AssetError;
pub use fetch::{
    AssetFetchError, AssetSource, RemoteAsset, fetch_and_materialize,
    fetch_and_materialize_with_inline, fetch_and_verify,
};
pub use materializer::{AssetCleanup, AssetMaterializer, MaterializedAsset, MaterializedAssets};

#[cfg(test)]
mod tests;

mod identity;
pub use identity::ensure_home_identity;

mod skills;
pub use skills::resolve_harness_skills;
