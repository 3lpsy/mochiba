use std::collections::BTreeMap;
use std::fmt;

use orch_runtime::{ProcessSignal, RuntimeError};
use serde::{Deserialize, Serialize};

/// Host-to-guest supervisor command sent over the private per-VM vsock UDS.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SupervisorRequest {
    Exec {
        executable: String,
        arguments: Vec<String>,
        environment: BTreeMap<String, String>,
        working_directory: String,
        home_directory: String,
        uid: Option<u32>,
        gid: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        proxy_ca_pem: Option<String>,
        #[serde(default)]
        has_workspace_drive: bool,
    },
    Stdin {
        data: Vec<u8>,
    },
    CloseStdin,
    Signal {
        signal: SupervisorSignal,
    },
    PtyOpen {
        pty_id: String,
        working_directory: String,
        home_directory: String,
        columns: u16,
        rows: u16,
        uid: Option<u32>,
        gid: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        command: Option<Vec<String>>,
    },
    PtyInput {
        pty_id: String,
        data_base64: String,
    },
    PtyResize {
        pty_id: String,
        columns: u16,
        rows: u16,
    },
    PtySignal {
        pty_id: String,
        signal: SupervisorSignal,
    },
    PtyClose {
        pty_id: String,
    },
}

impl fmt::Debug for SupervisorRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exec {
                executable,
                arguments,
                environment,
                working_directory,
                home_directory,
                uid,
                gid,
                proxy_ca_pem,
                has_workspace_drive,
            } => f
                .debug_struct("Exec")
                .field("executable", executable)
                .field("arguments_len", &arguments.len())
                .field("environment_keys", &environment.keys().collect::<Vec<_>>())
                .field("environment_values", &"[REDACTED]")
                .field("working_directory", working_directory)
                .field("home_directory", home_directory)
                .field("uid", uid)
                .field("gid", gid)
                .field("has_proxy_ca_pem", &proxy_ca_pem.is_some())
                .field("has_workspace_drive", has_workspace_drive)
                .finish(),
            Self::Stdin { data } => f.debug_struct("Stdin").field("bytes", &data.len()).finish(),
            Self::CloseStdin => f.write_str("CloseStdin"),
            Self::Signal { signal } => f.debug_struct("Signal").field("signal", signal).finish(),
            Self::PtyOpen {
                pty_id,
                columns,
                rows,
                ..
            } => f
                .debug_struct("PtyOpen")
                .field("pty_id", pty_id)
                .field("columns", columns)
                .field("rows", rows)
                .finish(),
            Self::PtyInput {
                pty_id,
                data_base64,
            } => f
                .debug_struct("PtyInput")
                .field("pty_id", pty_id)
                .field("encoded_bytes", &data_base64.len())
                .finish(),
            Self::PtyResize {
                pty_id,
                columns,
                rows,
            } => f
                .debug_struct("PtyResize")
                .field("pty_id", pty_id)
                .field("columns", columns)
                .field("rows", rows)
                .finish(),
            Self::PtySignal { pty_id, signal } => f
                .debug_struct("PtySignal")
                .field("pty_id", pty_id)
                .field("signal", signal)
                .finish(),
            Self::PtyClose { pty_id } => {
                f.debug_struct("PtyClose").field("pty_id", pty_id).finish()
            }
        }
    }
}

/// Guest-to-host supervisor event emitted over the session vsock stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SupervisorEvent {
    Stdout {
        data: Vec<u8>,
    },
    Stderr {
        data: Vec<u8>,
    },
    Exited {
        code: Option<i32>,
        signal: Option<i32>,
    },
    Error {
        message: String,
    },
    PtyOpened {
        pty_id: String,
    },
    PtyOutput {
        pty_id: String,
        data_base64: String,
    },
    PtyClosed {
        pty_id: String,
        code: Option<i32>,
        signal: Option<i32>,
    },
    PtyError {
        pty_id: String,
        message: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SupervisorSignal {
    Interrupt,
    Terminate,
    Kill,
}

impl TryFrom<ProcessSignal> for SupervisorSignal {
    type Error = RuntimeError;

    fn try_from(value: ProcessSignal) -> Result<Self, Self::Error> {
        match value {
            ProcessSignal::Interrupt => Ok(Self::Interrupt),
            ProcessSignal::Terminate => Ok(Self::Terminate),
            ProcessSignal::Kill => Ok(Self::Kill),
            ProcessSignal::Suspend | ProcessSignal::Resume => {
                Err(RuntimeError::Unsupported("Firecracker process suspension"))
            }
        }
    }
}
