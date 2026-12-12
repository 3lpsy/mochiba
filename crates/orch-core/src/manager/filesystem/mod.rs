#[cfg(target_os = "linux")]
mod authorize;
mod dispatch;
mod prepare;

pub(crate) use prepare::PreparedFilesystem;

#[cfg(all(test, target_os = "linux"))]
mod tests;
