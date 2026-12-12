use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::DeployError;

const MAX_STATE_DIR_BYTES: usize = 256;
const MAX_ENDPOINT_BYTES: usize = 2_048;

/// The enrollment token is scoped to one worker and is never printed or returned to the browser.
pub struct Bootstrap {
    pub endpoint: String,
    pub server_ca: String,
    pub token: String,
    pub orchestrator_config: String,
}

impl Bootstrap {
    pub fn machine_name(id: Uuid) -> String {
        format!("mochiba-{id}")
    }

    /// Strictly parse a canonical `"mochiba-<uuid>"` machine name back into its UUID.
    pub fn parse_machine_name(name: &str) -> Option<Uuid> {
        let rest = name.strip_prefix("mochiba-")?;
        let id = Uuid::parse_str(rest).ok()?;
        (Self::machine_name(id) == name).then_some(id)
    }

    /// Verifies JIT bootstrap carries only enrollment credentials, never Vault/SSH/provider secrets.
    pub fn ensure_zero_secret(&self) -> Result<(), DeployError> {
        const FORBIDDEN_MARKERS: &[&str] = &[
            "BEGIN OPENSSH PRIVATE KEY",
            "BEGIN RSA PRIVATE KEY",
            "BEGIN EC PRIVATE KEY",
            "BEGIN DSA PRIVATE KEY",
            "BEGIN ENCRYPTED PRIVATE KEY",
            "BEGIN PRIVATE KEY",
        ];
        if self.token.trim().is_empty()
            || self.server_ca.trim().is_empty()
            || self.orchestrator_config.trim().is_empty()
        {
            return Err(DeployError::Invalid);
        }
        if FORBIDDEN_MARKERS.iter().any(|marker| {
            self.orchestrator_config.contains(marker) || self.server_ca.contains(marker)
        }) {
            return Err(DeployError::Invalid);
        }
        Ok(())
    }

    /// Build a PID 1 POSIX shell init script for OCI-derived VM guests without systemd.
    pub fn oci_init_script(&self, id: Uuid, state_dir: &str) -> Result<String, DeployError> {
        self.ensure_zero_secret()?;
        if !is_valid_state_dir(state_dir) || !is_valid_endpoint(&self.endpoint) {
            return Err(DeployError::Invalid);
        }
        let quoted_endpoint = shell_single_quote(&self.endpoint);
        let quoted_machine_name = shell_single_quote(&Self::machine_name(id));
        Ok(format!(
            r#"#!/bin/sh
set -eu

export PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
STATE_DIR='{state_dir}'
ENDPOINT={quoted_endpoint}
MACHINE_NAME={quoted_machine_name}

if [ -r /var/lib/mochiba/bootstrap/endpoint ]; then
  ENDPOINT="$(cat /var/lib/mochiba/bootstrap/endpoint)"
fi
if [ -r /var/lib/mochiba/bootstrap/machine-name ]; then
  MACHINE_NAME="$(cat /var/lib/mochiba/bootstrap/machine-name)"
fi

mount_if_needed() {{
  target="$1"
  fstype="$2"
  opts="$3"
  mkdir -p "$target"
  if ! grep -qs " $target " /proc/mounts 2>/dev/null; then
    mount -t "$fstype" -o "$opts" "$fstype" "$target" 2>/dev/null || true
  fi
}}

mkdir -p /proc /sys /dev /tmp
mount -t proc proc /proc 2>/dev/null || true
mount_if_needed /sys sysfs nosuid,noexec,nodev
mount_if_needed /dev devtmpfs nosuid,mode=0755
mount_if_needed /tmp tmpfs nosuid,nodev,mode=1777

if command -v ip >/dev/null 2>&1; then
  ip link set lo up || true
fi

if [ -f /var/lib/mochiba/bootstrap/resolv.conf ]; then
  mkdir -p /etc
  cp /var/lib/mochiba/bootstrap/resolv.conf /etc/resolv.conf
  chmod 0644 /etc/resolv.conf
elif [ -r /proc/net/pnp ] && [ ! -s /etc/resolv.conf ]; then
  mkdir -p /etc
  grep '^nameserver ' /proc/net/pnp > /etc/resolv.conf || true
  chmod 0644 /etc/resolv.conf || true
fi

if command -v ip >/dev/null 2>&1 && ip link show eth0 >/dev/null 2>&1; then
  if ! ip -4 addr show dev eth0 scope global 2>/dev/null | grep -q 'inet '; then
    ip link set eth0 up || true
    if command -v udhcpc >/dev/null 2>&1; then
      udhcpc -i eth0 -n -q || true
    elif command -v dhclient >/dev/null 2>&1; then
      dhclient -1 eth0 || true
    fi
  fi
fi

mkdir -p "$STATE_DIR/workspaces" "$STATE_DIR/identity" "$STATE_DIR/sessions"
chown -R 10001:10001 /var/lib/mochiba/bootstrap "$STATE_DIR"
chmod 0700 /var/lib/mochiba/bootstrap "$STATE_DIR" "$STATE_DIR/workspaces" "$STATE_DIR/identity"
chmod 0700 "$STATE_DIR/sessions"
chmod 0400 /var/lib/mochiba/bootstrap/token /var/lib/mochiba/bootstrap/ca.pem /var/lib/mochiba/bootstrap/worker.toml

export HOME="$STATE_DIR"
export GATEHOUSE_ORCH_CONFIG=/var/lib/mochiba/bootstrap/worker.toml

exec setpriv --reuid=10001 --regid=10001 --clear-groups --no-new-privs \
  /bin/sh -c 'set -eu; umask 077; gatehouse orchestrator enroll --endpoint "$1" --server-ca /var/lib/mochiba/bootstrap/ca.pem --bootstrap-token-file /var/lib/mochiba/bootstrap/token --machine-name "$2" --identity-dir "$HOME/identity"; rm -f /var/lib/mochiba/bootstrap/token; exec gatehouse orchestrator daemon --identity-dir "$HOME/identity"' \
  worker "$ENDPOINT" "$MACHINE_NAME"
"#
        ))
    }

    /// Images contain Gatehouse and an unprivileged worker account. No private machine key leaves the guest.
    pub fn cloud_config(&self, id: Uuid) -> Result<String, DeployError> {
        self.ensure_zero_secret()?;
        if !is_valid_systemd_endpoint(&self.endpoint) {
            return Err(DeployError::Invalid);
        }
        let files = [
            ("token", self.token.as_str()),
            ("ca.pem", self.server_ca.as_str()),
            ("worker.toml", self.orchestrator_config.as_str()),
        ]
        .map(|(name, content)| {
            json!({
                "path":format!("/var/lib/mochiba/bootstrap/{name}"), "owner":"gatehouse:gatehouse",
                "permissions":"0400", "encoding":"b64", "content":STANDARD.encode(content)
            })
        });
        let mut files = Vec::from(files);
        let enroll_cmd = "/bin/sh -c 'set -eu; if [ ! -s /var/lib/mochiba-worker/identity/identity.json ]; then /usr/bin/gatehouse orchestrator enroll --endpoint \"$1\" --server-ca /var/lib/mochiba/bootstrap/ca.pem --bootstrap-token-file /var/lib/mochiba/bootstrap/token --machine-name \"$2\" --identity-dir /var/lib/mochiba-worker/identity; rm -f /var/lib/mochiba/bootstrap/token; fi' worker";
        let unit = format!(
            "[Unit]\nAfter=network-online.target\nWants=network-online.target\n[Service]\nUser=gatehouse\nGroup=gatehouse\nUMask=0077\nStateDirectory=mochiba-worker\nEnvironment=GATEHOUSE_ORCH_CONFIG=/var/lib/mochiba/bootstrap/worker.toml\nExecStartPre=/usr/bin/mkdir -p /var/lib/mochiba-worker/workspaces /var/lib/mochiba-worker/sessions\nExecStartPre={enroll_cmd} {} {}\nExecStart=/usr/bin/gatehouse orchestrator daemon --identity-dir /var/lib/mochiba-worker/identity\nRestart=on-failure\nRestartSec=5\n[Install]\nWantedBy=multi-user.target\n",
            self.endpoint,
            Self::machine_name(id)
        );
        files.push(json!({"path":"/etc/systemd/system/mochiba-worker.service","permissions":"0644","encoding":"b64","content":STANDARD.encode(unit)}));
        let body: Value = json!({"write_files":files,"runcmd":[["systemctl","daemon-reload"],["systemctl","enable","--now","mochiba-worker.service"]]});
        Ok(format!("#cloud-config\n{body}\n"))
    }
}

fn is_valid_state_dir(path: &str) -> bool {
    path.starts_with('/')
        && path.len() > 1
        && path.len() <= MAX_STATE_DIR_BYTES
        && !path.ends_with('/')
        && !path.contains("//")
        && path
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'_' | b'-'))
}

fn is_valid_endpoint(endpoint: &str) -> bool {
    !endpoint.is_empty()
        && endpoint.len() <= MAX_ENDPOINT_BYTES
        && !endpoint.bytes().any(|byte| byte < 0x20 || byte == 0x7f)
}

fn is_valid_systemd_endpoint(endpoint: &str) -> bool {
    is_valid_endpoint(endpoint)
        && !endpoint
            .bytes()
            .any(|byte| byte.is_ascii_whitespace() || matches!(byte, b'%' | b'\'' | b'"' | b'\\'))
}

fn shell_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}
