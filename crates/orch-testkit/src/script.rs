use std::net::SocketAddr;

use orch_runtime::{ProcessEndpoint, ProcessExit};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptedFailure {
    Backend(String),
    Unsupported(&'static str),
    Timeout(&'static str),
}

impl ScriptedFailure {
    pub(crate) fn into_runtime_error(self) -> orch_runtime::RuntimeError {
        match self {
            Self::Backend(message) => orch_runtime::RuntimeError::Backend(message),
            Self::Unsupported(feature) => orch_runtime::RuntimeError::Unsupported(feature),
            Self::Timeout(operation) => orch_runtime::RuntimeError::Timeout(operation),
        }
    }
}

#[derive(Debug, Clone)]
#[must_use]
pub struct ProcessScript {
    pub stdout_chunks: Vec<Vec<u8>>,
    pub stderr_chunks: Vec<Vec<u8>>,
    pub endpoints: Vec<ProcessEndpoint>,
    pub exit: ProcessExit,
    pub is_wait_until_signaled: bool,
    pub spawn_failure: Option<ScriptedFailure>,
    pub write_failure: Option<ScriptedFailure>,
    pub stdout_failure: Option<ScriptedFailure>,
    pub stderr_failure: Option<ScriptedFailure>,
    pub signal_failure: Option<ScriptedFailure>,
}

impl Default for ProcessScript {
    fn default() -> Self {
        Self {
            stdout_chunks: Vec::new(),
            stderr_chunks: Vec::new(),
            endpoints: Vec::new(),
            exit: ProcessExit {
                code: Some(0),
                signal: None,
                is_success: true,
            },
            is_wait_until_signaled: false,
            spawn_failure: None,
            write_failure: None,
            stdout_failure: None,
            stderr_failure: None,
            signal_failure: None,
        }
    }
}

impl ProcessScript {
    pub fn stdout_lines(lines: impl IntoIterator<Item = impl AsRef<str>>) -> Self {
        Self {
            stdout_chunks: lines
                .into_iter()
                .map(|line| format!("{}\n", line.as_ref()).into_bytes())
                .collect(),
            ..Self::default()
        }
    }

    pub fn failing_spawn(failure: ScriptedFailure) -> Self {
        Self {
            spawn_failure: Some(failure),
            ..Self::default()
        }
    }

    pub fn with_stderr_lines(mut self, lines: impl IntoIterator<Item = impl AsRef<str>>) -> Self {
        self.stderr_chunks = lines
            .into_iter()
            .map(|line| format!("{}\n", line.as_ref()).into_bytes())
            .collect();
        self
    }

    pub fn with_endpoint(mut self, name: impl Into<String>, address: SocketAddr) -> Self {
        self.endpoints.push(ProcessEndpoint {
            name: name.into(),
            address,
        });
        self
    }

    pub fn with_exit(mut self, exit: ProcessExit) -> Self {
        self.exit = exit;
        self
    }

    pub fn with_exit_code(mut self, code: i32) -> Self {
        self.exit = ProcessExit {
            code: Some(code),
            signal: None,
            is_success: code == 0,
        };
        self
    }

    /// Hold `wait()` open until a terminating signal (`Interrupt`, `Terminate`, or `Kill`) arrives.
    pub fn with_wait_until_signaled(mut self) -> Self {
        self.is_wait_until_signaled = true;
        self
    }

    pub fn with_write_failure(mut self, failure: ScriptedFailure) -> Self {
        self.write_failure = Some(failure);
        self
    }

    pub fn with_stdout_failure(mut self, failure: ScriptedFailure) -> Self {
        self.stdout_failure = Some(failure);
        self
    }

    pub fn with_stderr_failure(mut self, failure: ScriptedFailure) -> Self {
        self.stderr_failure = Some(failure);
        self
    }

    pub fn with_signal_failure(mut self, failure: ScriptedFailure) -> Self {
        self.signal_failure = Some(failure);
        self
    }
}
