mod backend;
mod client;
mod config;
mod network;
mod vm;

pub use config::{FiremageConfig, FiremageRemoteRootfs};

#[cfg(test)]
mod tests;
