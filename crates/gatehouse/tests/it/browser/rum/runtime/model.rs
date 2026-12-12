use super::super::super::{
    model::{Page, Result},
    process::Process,
};
use super::super::{collector::Collector, front::Front};

#[derive(Clone, Copy)]
pub enum Mode {
    Untrusted,
    Trusted,
    RustBridge,
}
impl Mode {
    pub fn capture_name(self) -> &'static str {
        match self {
            Self::Untrusted => "rum-untrusted",
            Self::Trusted => "rum-trusted",
            Self::RustBridge => "rum-rust-error",
        }
    }
}
pub struct Runtime {
    pub page: Page,
    pub front: Front,
    pub collector: Option<Collector>,
    pub source: Option<&'static str>,
    pub(super) processes: Vec<Process>,
    pub(super) directory: Option<tempfile::TempDir>,
}
impl Runtime {
    pub fn root(&self) -> Result<&std::path::Path> {
        self.directory
            .as_ref()
            .map(tempfile::TempDir::path)
            .ok_or_else(|| "RUM runtime is already closed".into())
    }
}
