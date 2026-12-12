use std::fmt::Write;
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

pub fn logs(root: &Path) -> String {
    let mut out = String::new();
    for name in ["server.log", "driver.log", "chrome.log"] {
        if let Ok(mut file) = File::open(root.join(name)) {
            let size = file.metadata().map_or(0, |metadata| metadata.len());
            let _ = file.seek(SeekFrom::Start(size.saturating_sub(16000)));
            let mut raw = Vec::new();
            let _ = file.take(16000).read_to_end(&mut raw);
            let _ = write!(out, "\n{name}:\n{}", String::from_utf8_lossy(&raw));
        }
    }
    out
}

pub struct Startup {
    root: PathBuf,
    complete: bool,
}
impl Startup {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_owned(),
            complete: false,
        }
    }
    pub fn finish(&mut self) {
        self.complete = true;
    }
}
impl Drop for Startup {
    fn drop(&mut self) {
        if !self.complete {
            eprintln!("browser startup failed:{}", logs(&self.root));
        }
    }
}
