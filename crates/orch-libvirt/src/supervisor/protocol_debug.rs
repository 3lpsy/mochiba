use std::fmt;

use super::protocol::{SupervisorAuthFile, SupervisorExecSpec, SupervisorMount, SupervisorRequest};

impl fmt::Debug for SupervisorRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exec(spec) => f.debug_tuple("Exec").field(spec).finish(),
            Self::Stdin { data_base64 } => f
                .debug_struct("Stdin")
                .field("encoded_bytes", &data_base64.len())
                .finish(),
            Self::CloseStdin => f.write_str("CloseStdin"),
            Self::Signal { signal } => f.debug_struct("Signal").field("signal", signal).finish(),
            Self::PtyOpen { pty_id, .. } => {
                f.debug_struct("PtyOpen").field("pty_id", pty_id).finish()
            }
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
            Self::PortOpen { stream_id, port } => f
                .debug_struct("PortOpen")
                .field("stream_id", stream_id)
                .field("port", port)
                .finish(),
            Self::PortData {
                stream_id,
                data_base64,
            } => f
                .debug_struct("PortData")
                .field("stream_id", stream_id)
                .field("encoded_bytes", &data_base64.len())
                .finish(),
            Self::PortClose { stream_id } => f
                .debug_struct("PortClose")
                .field("stream_id", stream_id)
                .finish(),
        }
    }
}

impl fmt::Debug for SupervisorMount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SupervisorMount")
            .field("tag", &self.tag)
            .field("target", &self.target)
            .field("is_read_only", &self.is_read_only)
            .finish()
    }
}

impl fmt::Debug for SupervisorExecSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let env_keys: Vec<&str> = self.environment.keys().map(String::as_str).collect();
        f.debug_struct("SupervisorExecSpec")
            .field("executable", &self.executable)
            .field("arguments_len", &self.arguments.len())
            .field("working_directory", &self.working_directory)
            .field("home_directory", &self.home_directory)
            .field("uid", &self.uid)
            .field("gid", &self.gid)
            .field("environment_keys", &env_keys)
            .field("environment_values", &"[REDACTED]")
            .field("auth_files", &self.auth_files)
            .field("mounts", &self.mounts)
            .field("has_proxy_ca_pem", &self.proxy_ca_pem.is_some())
            .finish()
    }
}

impl fmt::Debug for SupervisorAuthFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SupervisorAuthFile")
            .field("harness", &self.harness)
            .field("content_base64", &"[REDACTED]")
            .finish()
    }
}
