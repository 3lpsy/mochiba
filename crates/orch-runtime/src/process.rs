use std::fmt;
use std::net::SocketAddr;

use async_trait::async_trait;
use bytes::Bytes;

use crate::{PersistedRuntimeIdentity, RuntimeError};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RuntimeProcessId(String);

impl RuntimeProcessId {
    pub fn parse(value: impl Into<String>) -> Result<Self, RuntimeError> {
        let value = value.into();
        if value.trim().is_empty() || value.len() > 512 || value.contains('\0') {
            return Err(RuntimeError::invalid("process_id", "has an invalid value"));
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for RuntimeProcessId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessEndpoint {
    pub name: String,
    pub address: SocketAddr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessSignal {
    Interrupt,
    Terminate,
    Kill,
    Suspend,
    Resume,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessExit {
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub is_success: bool,
}

#[async_trait]
pub trait RunningProcess: Send + Sync {
    fn id(&self) -> &RuntimeProcessId;

    fn persisted_identity(&self) -> PersistedRuntimeIdentity {
        PersistedRuntimeIdentity::Opaque {
            process_id: self.id().as_str().to_owned(),
        }
    }

    fn endpoints(&self) -> &[ProcessEndpoint];

    async fn write_stdin(&self, bytes: &[u8]) -> Result<(), RuntimeError>;

    async fn close_stdin(&self) -> Result<(), RuntimeError>;

    async fn read_stdout(&self) -> Result<Option<Bytes>, RuntimeError>;

    async fn read_stderr(&self) -> Result<Option<Bytes>, RuntimeError>;

    async fn signal(&self, signal: ProcessSignal) -> Result<(), RuntimeError>;

    async fn wait(&self) -> Result<ProcessExit, RuntimeError>;
}
