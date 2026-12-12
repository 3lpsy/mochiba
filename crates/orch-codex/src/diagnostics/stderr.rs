use std::sync::{Arc, Mutex};
use std::time::Duration;

use orch_runtime::RunningProcess;
use tokio::task::JoinHandle;
use tokio::time::timeout;

const MAX_DIAGNOSTIC_BYTES: usize = 8_192;

pub(crate) struct StderrDiagnostics {
    summary: Arc<Mutex<Summary>>,
    task: JoinHandle<()>,
    finished: Arc<tokio::sync::Notify>,
}

#[derive(Default)]
pub(super) struct Summary {
    pub(super) bytes: usize,
    pub(super) reason: Option<&'static str>,
    pub(super) is_finished: bool,
}

impl StderrDiagnostics {
    pub(crate) fn spawn(process: Arc<dyn RunningProcess>) -> Self {
        let summary = Arc::new(Mutex::new(Summary::default()));
        let output = Arc::clone(&summary);
        let finished = Arc::new(tokio::sync::Notify::new());
        let signal = Arc::clone(&finished);
        let task = tokio::spawn(async move {
            let mut pending = Vec::new();
            while let Ok(Some(chunk)) = process.read_stderr().await {
                let Ok(mut summary) = output.lock() else {
                    return;
                };
                summary.bytes = summary.bytes.saturating_add(chunk.len());
                for byte in chunk {
                    pending.push(byte);
                    if byte == b'\n' || pending.len() == MAX_DIAGNOSTIC_BYTES {
                        if let Some(reason) = classify(&pending) {
                            summary.reason = Some(reason);
                        }
                        pending.clear();
                    }
                }
            }
            if let Ok(mut summary) = output.lock() {
                if let Some(reason) = classify(&pending) {
                    summary.reason = Some(reason);
                }
                summary.is_finished = true;
            }
            signal.notify_one();
        });
        Self {
            summary,
            task,
            finished,
        }
    }

    pub(crate) async fn report(&self, process: &Arc<dyn RunningProcess>) {
        let exit = timeout(Duration::from_millis(250), process.wait())
            .await
            .ok()
            .and_then(Result::ok);
        // Let the independent stderr reader finish without allowing inherited pipes to block startup.
        if !self.task.is_finished() {
            let _ = timeout(Duration::from_millis(250), self.finished.notified()).await;
        }
        if let Ok(summary) = self.summary.lock() {
            tracing::warn!(
                exit_code = exit.and_then(|exit| exit.code),
                signal = exit.and_then(|exit| exit.signal),
                reason = summary.reason.unwrap_or("unclassified_startup_failure"),
                stderr_bytes = summary.bytes,
                stderr_complete = summary.is_finished,
                "Codex process failed during startup"
            );
        }
    }
}

impl Drop for StderrDiagnostics {
    fn drop(&mut self) {
        self.task.abort();
    }
}

// Emit fixed diagnostic categories only; provider stderr can contain credentials and prompts.
pub(super) fn classify(bytes: &[u8]) -> Option<&'static str> {
    let text = String::from_utf8_lossy(bytes).to_ascii_lowercase();
    if text.contains("codex_home") && text.contains("does not exist") {
        Some("codex_home_missing")
    } else if text.contains("permission denied") {
        Some("filesystem_permission_denied")
    } else if text.contains("error while loading shared libraries") {
        Some("runtime_library_missing")
    } else if text.contains("cannot find module") || text.contains("missing optional dependency") {
        Some("codex_installation_incomplete")
    } else if text.contains("unexpected argument") || text.contains("unrecognized subcommand") {
        Some("codex_cli_incompatible")
    } else if text.contains("error loading config") || text.contains("error parsing config") {
        Some("codex_configuration_invalid")
    } else if text.contains("address already in use") {
        Some("listener_address_in_use")
    } else {
        None
    }
}
