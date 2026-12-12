use std::sync::Arc;

use async_trait::async_trait;
use bytes::Bytes;
use orch_runtime::{
    PersistedRuntimeIdentity, ProcessEndpoint, ProcessExit, ProcessSignal, RunningProcess,
    RuntimeError, RuntimeProcessId,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout};
use tokio::sync::Mutex;

use crate::platform::{kill_process_group_if_present, signal_process};

pub(crate) struct LocalProcess {
    id: RuntimeProcessId,
    pid: u32,
    identity: PersistedRuntimeIdentity,
    endpoints: Vec<ProcessEndpoint>,
    child: Mutex<ChildState>,
    stdin: Mutex<Option<ChildStdin>>,
    stdout: Mutex<ChildStdout>,
    stderr: Mutex<ChildStderr>,
}

struct ChildState {
    child: Child,
    exit: Option<ProcessExit>,
    is_group_cleaned: bool,
}

impl LocalProcess {
    pub(crate) fn new(
        id: RuntimeProcessId,
        pid: u32,
        identity: PersistedRuntimeIdentity,
        endpoints: Vec<ProcessEndpoint>,
        mut child: Child,
    ) -> Result<Arc<Self>, RuntimeError> {
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| RuntimeError::Backend("child stdin was not piped".to_owned()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| RuntimeError::Backend("child stdout was not piped".to_owned()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| RuntimeError::Backend("child stderr was not piped".to_owned()))?;
        Ok(Arc::new(Self {
            id,
            pid,
            identity,
            endpoints,
            child: Mutex::new(ChildState {
                child,
                exit: None,
                is_group_cleaned: false,
            }),
            stdin: Mutex::new(Some(stdin)),
            stdout: Mutex::new(stdout),
            stderr: Mutex::new(stderr),
        }))
    }

    pub(crate) async fn inspect(&self) -> Result<Option<ProcessExit>, RuntimeError> {
        let mut state = self.child.lock().await;
        if let Some(exit) = state.exit {
            return Ok(Some(exit));
        }
        let status = state
            .child
            .try_wait()
            .map_err(|error| RuntimeError::io("inspect local process", error))?;
        if let Some(status) = status {
            let exit = process_exit(status);
            state.exit = Some(exit);
            if !state.is_group_cleaned {
                let _ = kill_process_group_if_present(self.pid);
                state.is_group_cleaned = true;
            }
            Ok(Some(exit))
        } else {
            Ok(None)
        }
    }

    pub(crate) async fn destroy(&self) -> Result<(), RuntimeError> {
        let mut state = self.child.lock().await;
        let signal_error = if state.is_group_cleaned {
            None
        } else {
            kill_process_group_if_present(self.pid).err()
        };
        if state.exit.is_none() {
            match state.child.wait().await {
                Ok(status) => {
                    state.exit = Some(process_exit(status));
                }
                Err(error) => {
                    return Err(signal_error
                        .unwrap_or_else(|| RuntimeError::io("wait for local process", error)));
                }
            }
        }
        if !state.is_group_cleaned {
            let cleanup_error = kill_process_group_if_present(self.pid).err();
            state.is_group_cleaned = true;
            if let Some(error) = signal_error.or(cleanup_error) {
                return Err(error);
            }
        }
        Ok(())
    }
}

#[async_trait]
impl RunningProcess for LocalProcess {
    fn id(&self) -> &RuntimeProcessId {
        &self.id
    }

    fn persisted_identity(&self) -> PersistedRuntimeIdentity {
        self.identity.clone()
    }

    fn endpoints(&self) -> &[ProcessEndpoint] {
        &self.endpoints
    }

    async fn write_stdin(&self, bytes: &[u8]) -> Result<(), RuntimeError> {
        let mut stdin = self.stdin.lock().await;
        let stdin = stdin
            .as_mut()
            .ok_or_else(|| RuntimeError::ProcessUnavailable(self.id.to_string()))?;
        stdin
            .write_all(bytes)
            .await
            .map_err(|error| RuntimeError::io("write local process stdin", error))?;
        stdin
            .flush()
            .await
            .map_err(|error| RuntimeError::io("flush local process stdin", error))
    }

    async fn close_stdin(&self) -> Result<(), RuntimeError> {
        let mut stdin = self.stdin.lock().await;
        if let Some(mut handle) = stdin.take() {
            handle
                .shutdown()
                .await
                .map_err(|error| RuntimeError::io("close local process stdin", error))?;
        }
        Ok(())
    }

    async fn read_stdout(&self) -> Result<Option<Bytes>, RuntimeError> {
        read_stream(&mut *self.stdout.lock().await, "read local process stdout").await
    }

    async fn read_stderr(&self) -> Result<Option<Bytes>, RuntimeError> {
        read_stream(&mut *self.stderr.lock().await, "read local process stderr").await
    }

    async fn signal(&self, signal: ProcessSignal) -> Result<(), RuntimeError> {
        signal_process(self.pid, signal)
    }

    async fn wait(&self) -> Result<ProcessExit, RuntimeError> {
        let mut state = self.child.lock().await;
        if let Some(exit) = state.exit {
            return Ok(exit);
        }
        let status = state
            .child
            .wait()
            .await
            .map_err(|error| RuntimeError::io("wait for local process", error))?;
        let exit = process_exit(status);
        state.exit = Some(exit);
        if !state.is_group_cleaned {
            let _ = kill_process_group_if_present(self.pid);
            state.is_group_cleaned = true;
        }
        Ok(exit)
    }
}

async fn read_stream<R: AsyncReadExt + Unpin>(
    stream: &mut R,
    operation: &'static str,
) -> Result<Option<Bytes>, RuntimeError> {
    let mut buffer = vec![0_u8; 8_192];
    let count = stream
        .read(&mut buffer)
        .await
        .map_err(|error| RuntimeError::io(operation, error))?;
    if count == 0 {
        Ok(None)
    } else {
        buffer.truncate(count);
        Ok(Some(Bytes::from(buffer)))
    }
}

fn process_exit(status: std::process::ExitStatus) -> ProcessExit {
    #[cfg(unix)]
    let signal = {
        use std::os::unix::process::ExitStatusExt;
        status.signal()
    };
    #[cfg(not(unix))]
    let signal = None;
    ProcessExit {
        code: status.code(),
        signal,
        is_success: status.success(),
    }
}
