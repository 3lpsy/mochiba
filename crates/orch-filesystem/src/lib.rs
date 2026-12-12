//! Host-side workspace filesystem authorization and Linux containment.

mod assets;
mod authorizer;
#[cfg(target_os = "linux")]
mod checkpoint;
#[cfg(target_os = "linux")]
mod chunked;
mod entry;
mod error;
#[cfg(target_os = "linux")]
mod local;
#[cfg(target_os = "linux")]
mod local_ops;
#[cfg(target_os = "linux")]
mod mount;
#[cfg(target_os = "linux")]
mod mutate;
#[cfg(target_os = "linux")]
mod owner;
#[cfg(target_os = "linux")]
mod read;
#[cfg(target_os = "linux")]
mod stage_attachment;
#[cfg(target_os = "linux")]
mod staging;
#[cfg(target_os = "linux")]
mod sys;
#[cfg(target_os = "linux")]
mod write;

pub use assets::AssetRoot;
pub use authorizer::FilesystemAuthorizer;
pub use error::FilesystemError;
#[cfg(target_os = "linux")]
pub use local::LocalFilesystem;
#[cfg(target_os = "linux")]
pub use owner::FileOwner;
#[cfg(target_os = "linux")]
pub use stage_attachment::AttachmentStageHandle;

#[cfg(all(test, target_os = "linux"))]
mod tests;
#[cfg(all(test, target_os = "linux"))]
mod tests_chunked;
