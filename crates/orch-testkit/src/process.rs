use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use bytes::Bytes;
use orch_runtime::{
    ProcessEndpoint, ProcessExit, ProcessSignal, RunningProcess, RuntimeError, RuntimeProcessId,
};
use tokio::sync::{Mutex, Notify};

use crate::ProcessScript;
use crate::script::ScriptedFailure;

pub(crate) struct ScriptedProcess {
    id: RuntimeProcessId,
    endpoints: Vec<ProcessEndpoint>,
    stdout: Mutex<VecDeque<Vec<u8>>>,
    stderr: Mutex<VecDeque<Vec<u8>>>,
    stdin: Mutex<Vec<Vec<u8>>>,
    signals: Mutex<Vec<ProcessSignal>>,
    exit_state: Mutex<ExitState>,
    exited: Notify,
    is_stdin_closed: AtomicBool,
    write_failure: Option<ScriptedFailure>,
    stdout_failure: Mutex<Option<ScriptedFailure>>,
    stderr_failure: Mutex<Option<ScriptedFailure>>,
    signal_failure: Option<ScriptedFailure>,
}

struct ExitState {
    default_exit: ProcessExit,
    observed_exit: Option<ProcessExit>,
    is_waiting_for_signal: bool,
}

impl ScriptedProcess {
    pub(crate) fn new(id: RuntimeProcessId, script: ProcessScript) -> Self {
        Self {
            id,
            endpoints: script.endpoints,
            stdout: Mutex::new(script.stdout_chunks.into()),
            stderr: Mutex::new(script.stderr_chunks.into()),
            stdin: Mutex::new(Vec::new()),
            signals: Mutex::new(Vec::new()),
            exit_state: Mutex::new(ExitState {
                default_exit: script.exit,
                observed_exit: None,
                is_waiting_for_signal: script.is_wait_until_signaled,
            }),
            exited: Notify::new(),
            is_stdin_closed: AtomicBool::new(false),
            write_failure: script.write_failure,
            stdout_failure: Mutex::new(script.stdout_failure),
            stderr_failure: Mutex::new(script.stderr_failure),
            signal_failure: script.signal_failure,
        }
    }

    pub(crate) async fn writes(&self) -> Vec<Vec<u8>> {
        self.stdin.lock().await.clone()
    }

    pub(crate) async fn signals(&self) -> Vec<ProcessSignal> {
        self.signals.lock().await.clone()
    }

    pub(crate) async fn observed_exit(&self) -> Option<ProcessExit> {
        self.exit_state.lock().await.observed_exit
    }
}

#[async_trait]
impl RunningProcess for ScriptedProcess {
    fn id(&self) -> &RuntimeProcessId {
        &self.id
    }

    fn endpoints(&self) -> &[ProcessEndpoint] {
        &self.endpoints
    }

    async fn write_stdin(&self, bytes: &[u8]) -> Result<(), RuntimeError> {
        if let Some(failure) = &self.write_failure {
            return Err(failure.clone().into_runtime_error());
        }
        if self.is_stdin_closed.load(Ordering::SeqCst) {
            return Err(RuntimeError::ProcessUnavailable(self.id.to_string()));
        }
        self.stdin.lock().await.push(bytes.to_vec());
        Ok(())
    }

    async fn close_stdin(&self) -> Result<(), RuntimeError> {
        self.is_stdin_closed.store(true, Ordering::SeqCst);
        Ok(())
    }

    async fn read_stdout(&self) -> Result<Option<Bytes>, RuntimeError> {
        if let Some(chunk) = self.stdout.lock().await.pop_front() {
            return Ok(Some(Bytes::from(chunk)));
        }
        if let Some(failure) = self.stdout_failure.lock().await.take() {
            return Err(failure.into_runtime_error());
        }
        Ok(None)
    }

    async fn read_stderr(&self) -> Result<Option<Bytes>, RuntimeError> {
        if let Some(chunk) = self.stderr.lock().await.pop_front() {
            return Ok(Some(Bytes::from(chunk)));
        }
        if let Some(failure) = self.stderr_failure.lock().await.take() {
            return Err(failure.into_runtime_error());
        }
        Ok(None)
    }

    async fn signal(&self, signal: ProcessSignal) -> Result<(), RuntimeError> {
        self.signals.lock().await.push(signal);
        if let Some(failure) = &self.signal_failure {
            return Err(failure.clone().into_runtime_error());
        }
        if let Some(code) = terminating_signal_number(signal) {
            let mut state = self.exit_state.lock().await;
            if state.observed_exit.is_none() {
                state.observed_exit = Some(ProcessExit {
                    code: None,
                    signal: Some(code),
                    is_success: false,
                });
            }
            state.is_waiting_for_signal = false;
            self.exited.notify_waiters();
        }
        Ok(())
    }

    async fn wait(&self) -> Result<ProcessExit, RuntimeError> {
        loop {
            let notified = self.exited.notified();
            {
                let mut state = self.exit_state.lock().await;
                if let Some(exit) = state.observed_exit {
                    return Ok(exit);
                }
                if !state.is_waiting_for_signal {
                    let exit = state.default_exit;
                    state.observed_exit = Some(exit);
                    return Ok(exit);
                }
            }
            notified.await;
        }
    }
}

fn terminating_signal_number(signal: ProcessSignal) -> Option<i32> {
    match signal {
        ProcessSignal::Interrupt => Some(2),
        ProcessSignal::Kill => Some(9),
        ProcessSignal::Terminate => Some(15),
        ProcessSignal::Suspend | ProcessSignal::Resume => None,
    }
}
