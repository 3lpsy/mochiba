use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use orch_driver::DriverError;
use orch_runtime::RunningProcess;

use crate::error;

const LISTENING: &str = "opencode server listening on http://127.0.0.1:";
const LISTENING_LIMIT: usize = 64 * 1024;

pub(super) fn drain_stdout(process: Arc<dyn RunningProcess>) {
    tokio::spawn(async move { while let Ok(Some(_)) = process.read_stdout().await {} });
}

pub(super) fn drain_stderr(process: Arc<dyn RunningProcess>) {
    tokio::spawn(async move { while let Ok(Some(_)) = process.read_stderr().await {} });
}

// Waits for OpenCode to name the loopback port it bound; only the child writes its stdout pipe.
pub(super) async fn listening_address(
    process: &dyn RunningProcess,
    timeout: Duration,
) -> Result<SocketAddr, DriverError> {
    tokio::time::timeout(timeout, read_listening_port(process))
        .await
        .map_err(|_| error::timeout())?
        .map(|port| SocketAddr::from((Ipv4Addr::LOCALHOST, port)))
}

async fn read_listening_port(process: &dyn RunningProcess) -> Result<u16, DriverError> {
    let (mut pending, mut seen) = (Vec::new(), 0_usize);
    loop {
        let chunk = process
            .read_stdout()
            .await?
            .ok_or_else(|| error::protocol("OpenCode exited before it reported its port"))?;
        seen += chunk.len();
        pending.extend_from_slice(&chunk);
        while let Some(end) = pending.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = pending.drain(..=end).collect();
            if let Some(port) = listening_port(&line)? {
                return Ok(port);
            }
        }
        if seen > LISTENING_LIMIT {
            return Err(error::protocol("OpenCode did not report its port"));
        }
    }
}

// `None` for any other line; a listening line must carry a nonzero port.
fn listening_port(line: &[u8]) -> Result<Option<u16>, DriverError> {
    let Some(port) = std::str::from_utf8(line)
        .ok()
        .and_then(|line| line.trim_end().strip_prefix(LISTENING))
    else {
        return Ok(None);
    };
    match port.parse::<u16>() {
        Ok(port) if port != 0 => Ok(Some(port)),
        _ => Err(error::protocol("OpenCode reported an invalid port")),
    }
}
