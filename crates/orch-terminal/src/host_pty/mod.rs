mod spawn;
#[cfg(all(test, target_os = "linux"))]
mod tests;

pub use spawn::{HostPtyProcess, PtyHardeningOptions};
