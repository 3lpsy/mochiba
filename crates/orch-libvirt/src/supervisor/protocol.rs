use std::collections::BTreeMap;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use orch_runtime::{LaunchSpec, RuntimeError, RuntimeIdentity};
use serde::{Deserialize, Serialize};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SupervisorRequest {
    Exec(SupervisorExecSpec),
    Stdin {
        data_base64: String,
    },
    CloseStdin,
    Signal {
        signal: String,
    },
    PtyOpen {
        pty_id: String,
        working_directory: String,
        home_directory: String,
        uid: u32,
        gid: u32,
        columns: u16,
        rows: u16,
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
        signal: String,
    },
    PtyClose {
        pty_id: String,
    },
    PortOpen {
        stream_id: String,
        port: u16,
    },
    PortData {
        stream_id: String,
        data_base64: String,
    },
    PortClose {
        stream_id: String,
    },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupervisorMount {
    pub tag: String,
    pub target: String,
    pub is_read_only: bool,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupervisorExecSpec {
    pub executable: String,
    pub arguments: Vec<String>,
    pub working_directory: String,
    pub home_directory: String,
    pub uid: u32,
    pub gid: u32,
    pub environment: BTreeMap<String, String>,
    pub auth_files: Vec<SupervisorAuthFile>,
    #[serde(default)]
    pub mounts: Vec<SupervisorMount>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_ca_pem: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupervisorAuthFile {
    pub harness: String,
    pub content_base64: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SupervisorEvent {
    Ready {
        domain_uuid: String,
        #[serde(default)]
        capabilities: Vec<String>,
    },
    Stdout {
        data_base64: String,
    },
    Stderr {
        data_base64: String,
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
    },
    PortOpened {
        stream_id: String,
    },
    PortData {
        stream_id: String,
        data_base64: String,
    },
    PortClose {
        stream_id: String,
    },
    PortError {
        stream_id: String,
        message: String,
    },
}

impl SupervisorExecSpec {
    pub fn from_launch_spec(spec: &LaunchSpec) -> Result<Self, RuntimeError> {
        let (uid, gid) = match spec.identity {
            RuntimeIdentity::Unix { uid, gid, .. } => (uid, gid),
            RuntimeIdentity::Current => {
                return Err(RuntimeError::invalid(
                    "identity",
                    "libvirt sessions require an explicit guest UID and GID",
                ));
            }
        };
        let working_directory = spec
            .working_directory
            .to_str()
            .ok_or_else(|| RuntimeError::invalid("working_directory", "must be valid UTF-8"))?
            .to_owned();
        let home_directory = spec
            .home_directory
            .to_str()
            .ok_or_else(|| RuntimeError::invalid("home_directory", "must be valid UTF-8"))?
            .to_owned();
        let environment = spec
            .environment
            .iter()
            .map(|(k, v)| (k.to_owned(), v.expose().to_owned()))
            .collect();
        let auth_files = spec
            .auth_files
            .iter()
            .map(|file| SupervisorAuthFile {
                harness: file.harness.to_string(),
                content_base64: BASE64.encode(file.content.expose_secret().as_bytes()),
            })
            .collect();
        let mounts = spec
            .mounts
            .iter()
            .enumerate()
            .map(|(index, mount)| {
                let target = mount
                    .target
                    .to_str()
                    .ok_or_else(|| RuntimeError::invalid("mounts.target", "must be valid UTF-8"))?
                    .to_owned();
                Ok(SupervisorMount {
                    tag: format!("gatehouse-mount-{index}"),
                    target,
                    is_read_only: mount.is_read_only,
                })
            })
            .collect::<Result<Vec<_>, RuntimeError>>()?;
        Ok(Self {
            executable: spec.executable.clone(),
            arguments: spec.arguments.clone(),
            working_directory,
            home_directory,
            uid,
            gid,
            environment,
            auth_files,
            mounts,
            proxy_ca_pem: spec.proxy_ca_pem.clone(),
        })
    }
}
