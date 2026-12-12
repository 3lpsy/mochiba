use std::sync::Arc;

use async_trait::async_trait;
use bytes::Bytes;
use orch_runtime::{
    PersistedRuntimeIdentity, ProcessEndpoint, ProcessExit, ProcessSignal, RunningProcess,
    RuntimeError, RuntimeProcessId,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};
use tokio::sync::Mutex;

pub(crate) struct DockerProcess {
    id: RuntimeProcessId,
    container_name: String,
    network_name: Option<String>,
    firewall_handle: Option<String>,
    docker_executable: String,
    endpoints: Vec<ProcessEndpoint>,
    child: Mutex<ChildState>,
    stdin: Mutex<Option<ChildStdin>>,
    stdout: Mutex<ChildStdout>,
    stderr: Mutex<ChildStderr>,
}

struct ChildState {
    child: Child,
    exit: Option<ProcessExit>,
}

impl DockerProcess {
    pub(crate) fn new(
        id: RuntimeProcessId,
        container_name: String,
        network_name: Option<String>,
        firewall_handle: Option<String>,
        docker_executable: String,
        endpoints: Vec<ProcessEndpoint>,
        mut child: Child,
    ) -> Result<Arc<Self>, RuntimeError> {
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| RuntimeError::Backend("Docker attach stdin was not piped".to_owned()))?;
        let stdout = child.stdout.take().ok_or_else(|| {
            RuntimeError::Backend("Docker attach stdout was not piped".to_owned())
        })?;
        let stderr = child.stderr.take().ok_or_else(|| {
            RuntimeError::Backend("Docker attach stderr was not piped".to_owned())
        })?;
        Ok(Arc::new(Self {
            id,
            container_name,
            network_name,
            firewall_handle,
            docker_executable,
            endpoints,
            child: Mutex::new(ChildState { child, exit: None }),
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
            .map_err(|error| RuntimeError::io("inspect Docker attach process", error))?;
        if let Some(status) = status {
            let exit = ProcessExit {
                code: status.code(),
                signal: None,
                is_success: status.success(),
            };
            state.exit = Some(exit);
            Ok(Some(exit))
        } else {
            Ok(None)
        }
    }

    async fn docker_signal(&self, signal: &str) -> Result<(), RuntimeError> {
        let output = Command::new(&self.docker_executable)
            .args(["kill", "--signal", signal, &self.container_name])
            .output()
            .await
            .map_err(|error| RuntimeError::io("signal Docker container", error))?;
        if !output.status.success() {
            return Err(RuntimeError::Backend(
                "Docker rejected the container signal".to_owned(),
            ));
        }
        Ok(())
    }
}

#[async_trait]
impl RunningProcess for DockerProcess {
    fn id(&self) -> &RuntimeProcessId {
        &self.id
    }

    fn persisted_identity(&self) -> PersistedRuntimeIdentity {
        PersistedRuntimeIdentity::Container {
            container_name: self.container_name.clone(),
            network_name: self.network_name.clone(),
            firewall_handle: self.firewall_handle.clone(),
        }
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
            .map_err(|error| RuntimeError::io("write Docker attach stdin", error))?;
        stdin
            .flush()
            .await
            .map_err(|error| RuntimeError::io("flush Docker attach stdin", error))
    }

    async fn close_stdin(&self) -> Result<(), RuntimeError> {
        if let Some(mut stdin) = self.stdin.lock().await.take() {
            stdin
                .shutdown()
                .await
                .map_err(|error| RuntimeError::io("close Docker attach stdin", error))?;
        }
        Ok(())
    }

    async fn read_stdout(&self) -> Result<Option<Bytes>, RuntimeError> {
        read_stream(&mut *self.stdout.lock().await, "read Docker attach stdout").await
    }

    async fn read_stderr(&self) -> Result<Option<Bytes>, RuntimeError> {
        read_stream(&mut *self.stderr.lock().await, "read Docker attach stderr").await
    }

    async fn signal(&self, signal: ProcessSignal) -> Result<(), RuntimeError> {
        if matches!(signal, ProcessSignal::Suspend | ProcessSignal::Resume) {
            return Err(RuntimeError::Unsupported("container process suspension"));
        }
        self.docker_signal(match signal {
            ProcessSignal::Interrupt => "INT",
            ProcessSignal::Terminate => "TERM",
            ProcessSignal::Kill => "KILL",
            ProcessSignal::Suspend | ProcessSignal::Resume => unreachable!(),
        })
        .await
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
            .map_err(|error| RuntimeError::io("wait for Docker attach", error))?;
        let exit = ProcessExit {
            code: status.code(),
            signal: None,
            is_success: status.success(),
        };
        state.exit = Some(exit);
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
