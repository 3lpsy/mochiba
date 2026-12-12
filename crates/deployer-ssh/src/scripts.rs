use deployer::Bootstrap;
use uuid::Uuid;

use crate::SshDeployConfig;

/// Single-line POSIX `/bin/sh` provision body (zero `'`, `\n`, `\r`, or `\` characters).
pub(crate) const PROVISION_SCRIPT: &str = concat!(
    r#"set -eu; umask 077; export LC_ALL=C TZ=UTC; "#,
    r#"BASE_DIR="$1"; MACHINE_NAME="$2"; GATEHOUSE_BIN="$3"; USE_SYSTEMD_RUN="$4"; "#,
    r#"LEASE_DIR="$BASE_DIR/$MACHINE_NAME"; "#,
    r#"if [ -L "$BASE_DIR" ]; then exit 2; fi; "#,
    r#"mkdir -p "$BASE_DIR"; chmod 0700 "$BASE_DIR"; "#,
    r#"if [ -L "$LEASE_DIR" ]; then exit 2; fi; "#,
    r#"if ! mkdir "$LEASE_DIR" 2>/dev/null; then "#,
    r#"if [ -L "$LEASE_DIR" ]; then exit 2; fi; "#,
    r#"if [ -e "$LEASE_DIR" ]; then exit 42; fi; "#,
    r#"exit 1; fi; "#,
    r#"chmod 0700 "$LEASE_DIR"; "#,
    r#"echo "$MACHINE_NAME" > "$LEASE_DIR/lease.id"; chmod 0600 "$LEASE_DIR/lease.id"; "#,
    r#"cleanup() { rm -f "$LEASE_DIR/bootstrap/token"; }; "#,
    r#"on_sig() { cleanup; exit 1; }; "#,
    r#"trap cleanup EXIT; trap on_sig HUP INT TERM; "#,
    r#"mkdir -p "$LEASE_DIR/bootstrap" "$LEASE_DIR/identity" "$LEASE_DIR/workspaces" "$LEASE_DIR/sessions"; "#,
    r#"chmod 0700 "$LEASE_DIR/bootstrap" "$LEASE_DIR/identity" "$LEASE_DIR/workspaces" "$LEASE_DIR/sessions"; "#,
    r#"tar -xf - -C "$LEASE_DIR/bootstrap"; "#,
    r#"chmod 0600 "$LEASE_DIR/bootstrap/ca.pem" "$LEASE_DIR/bootstrap/worker.toml" "$LEASE_DIR/bootstrap/token" "$LEASE_DIR/bootstrap/endpoint"; "#,
    r#"cd "$LEASE_DIR"; "#,
    r#"ENDPOINT=$(cat "$LEASE_DIR/bootstrap/endpoint"); "#,
    r#"[ -x "$GATEHOUSE_BIN" ]; "#,
    r#"export HOME="$LEASE_DIR" GATEHOUSE_ORCH_CONFIG="$LEASE_DIR/bootstrap/worker.toml" MOCHIBA_LEASE_ID="$MACHINE_NAME"; "#,
    r#""$GATEHOUSE_BIN" orchestrator enroll --endpoint "$ENDPOINT" --server-ca "$LEASE_DIR/bootstrap/ca.pem" --bootstrap-token-file "$LEASE_DIR/bootstrap/token" --machine-name "$MACHINE_NAME" --identity-dir "$LEASE_DIR/identity" --timeout-seconds 90; "#,
    r#"rm -f "$LEASE_DIR/bootstrap/token"; "#,
    r#"proc_start() { P="$1"; if [ -r "/proc/$P/stat" ]; then STAT=$(cat "/proc/$P/stat" 2>/dev/null || true); REST=${STAT##*) }; if [ -n "$REST" ] && [ "$REST" != "$STAT" ]; then set -f; set -- $REST; set +f; if [ $# -ge 20 ]; then shift 19; echo "proc:$1"; return 0; fi; fi; fi; LS=$(LC_ALL=C TZ=UTC ps -o lstart= -p "$P" 2>/dev/null || true); if [ -n "$LS" ]; then echo "ps:$LS"; fi; }; "#,
    r#"STARTED=0; "#,
    r#"if [ "$USE_SYSTEMD_RUN" = "1" ] && command -v systemd-run >/dev/null 2>&1; then "#,
    r#"if systemd-run --user --unit="$MACHINE_NAME" --collect -p UMask=0077 --working-directory="$LEASE_DIR" --setenv="HOME=$LEASE_DIR" --setenv="GATEHOUSE_ORCH_CONFIG=$LEASE_DIR/bootstrap/worker.toml" --setenv="MOCHIBA_LEASE_ID=$MACHINE_NAME" "$GATEHOUSE_BIN" orchestrator daemon --identity-dir "$LEASE_DIR/identity"; then "#,
    r#"echo "systemd-user" > "$LEASE_DIR/daemon.mode"; chmod 0600 "$LEASE_DIR/daemon.mode"; STARTED=1; "#,
    r#"fi; fi; "#,
    r#"if [ "$STARTED" = "0" ]; then "#,
    r#"DETACH_MODE="detached"; "#,
    r#"if command -v setsid >/dev/null 2>&1; then "#,
    r#"setsid "$GATEHOUSE_BIN" orchestrator daemon --identity-dir "$LEASE_DIR/identity" </dev/null >>"$LEASE_DIR/daemon.log" 2>&1 & "#,
    r#"PID=$!; DETACH_MODE="detached-pgrp"; "#,
    r#"else "#,
    r#"nohup "$GATEHOUSE_BIN" orchestrator daemon --identity-dir "$LEASE_DIR/identity" </dev/null >>"$LEASE_DIR/daemon.log" 2>&1 & "#,
    r#"PID=$!; "#,
    r#"fi; "#,
    r#"echo "$DETACH_MODE" > "$LEASE_DIR/daemon.mode"; "#,
    r#"echo "$PID" > "$LEASE_DIR/daemon.pid"; "#,
    r#"(proc_start "$PID" || true) > "$LEASE_DIR/daemon.start"; "#,
    r#"chmod 0600 "$LEASE_DIR/daemon.mode" "$LEASE_DIR/daemon.pid" "$LEASE_DIR/daemon.start"; "#,
    r#"kill -0 "$PID"; "#,
    r#"fi"#,
);

/// Single-line POSIX `/bin/sh` destroy body (zero `'`, `\n`, `\r`, or `\` characters).
pub(crate) const DESTROY_SCRIPT: &str = concat!(
    r#"set -eu; export LC_ALL=C TZ=UTC; BASE_DIR="$1"; MACHINE_NAME="$2"; LEASE_DIR="$BASE_DIR/$MACHINE_NAME"; "#,
    r#"if [ -L "$BASE_DIR" ] || [ -L "$LEASE_DIR" ]; then exit 2; fi; "#,
    r#"HAS_DIR=0; MODE=""; "#,
    r#"if [ -d "$LEASE_DIR" ]; then "#,
    r#"HAS_DIR=1; "#,
    r#"if [ -L "$LEASE_DIR/lease.id" ]; then exit 2; fi; "#,
    r#"if [ -f "$LEASE_DIR/lease.id" ]; then "#,
    r#"RECORDED=$(cat "$LEASE_DIR/lease.id" 2>/dev/null || true); "#,
    r#"if [ "$RECORDED" != "$MACHINE_NAME" ]; then exit 3; fi; "#,
    r#"else rmdir "$LEASE_DIR" 2>/dev/null || exit 3; exit 0; fi; "#,
    r#"if [ ! -L "$LEASE_DIR/daemon.mode" ] && [ -f "$LEASE_DIR/daemon.mode" ]; then MODE=$(cat "$LEASE_DIR/daemon.mode" 2>/dev/null || true); fi; "#,
    r#"fi; "#,
    r#"unit_stopped() { S="$1"; L="$2"; if [ "$L" = "not-found" ]; then return 0; fi; case "$S" in inactive|failed) return 0 ;; *) return 1 ;; esac; }; "#,
    r#"stop_unit() { "#,
    r#"systemctl --user stop "$MACHINE_NAME.service" 2>/dev/null || true; "#,
    r#"L=$(systemctl --user show -p LoadState --value "$MACHINE_NAME.service" 2>/dev/null) || exit 4; "#,
    r#"S=$(systemctl --user show -p ActiveState --value "$MACHINE_NAME.service" 2>/dev/null) || exit 4; "#,
    r#"if ! unit_stopped "$S" "$L"; then "#,
    r#"systemctl --user kill -s KILL "$MACHINE_NAME.service" 2>/dev/null || true; "#,
    r#"I=0; while [ "$I" -lt 5 ]; do "#,
    r#"L=$(systemctl --user show -p LoadState --value "$MACHINE_NAME.service" 2>/dev/null) || exit 4; "#,
    r#"S=$(systemctl --user show -p ActiveState --value "$MACHINE_NAME.service" 2>/dev/null) || exit 4; "#,
    r#"if unit_stopped "$S" "$L"; then break; fi; "#,
    r#"sleep 1; I=$((I + 1)); done; "#,
    r#"L=$(systemctl --user show -p LoadState --value "$MACHINE_NAME.service" 2>/dev/null) || exit 4; "#,
    r#"S=$(systemctl --user show -p ActiveState --value "$MACHINE_NAME.service" 2>/dev/null) || exit 4; "#,
    r#"if ! unit_stopped "$S" "$L"; then exit 4; fi; "#,
    r#"fi; "#,
    r#"systemctl --user reset-failed "$MACHINE_NAME.service" 2>/dev/null || true; }; "#,
    r#"if [ "$MODE" = "systemd-user" ]; then "#,
    r#"command -v systemctl >/dev/null 2>&1 || exit 4; "#,
    r#"LOAD=$(systemctl --user show -p LoadState --value "$MACHINE_NAME.service" 2>/dev/null) || exit 4; "#,
    r#"if [ "$LOAD" != "not-found" ]; then "#,
    r#"WD=$(systemctl --user show -p WorkingDirectory --value "$MACHINE_NAME.service" 2>/dev/null) || exit 4; "#,
    r#"if [ -n "$WD" ] && [ "$WD" != "$LEASE_DIR" ]; then exit 3; fi; "#,
    r#"stop_unit; fi; "#,
    r#"elif command -v systemctl >/dev/null 2>&1; then "#,
    r#"WD=$(systemctl --user show -p WorkingDirectory --value "$MACHINE_NAME.service" 2>/dev/null || true); "#,
    r#"if [ "$WD" = "$LEASE_DIR" ]; then stop_unit; fi; "#,
    r#"fi; "#,
    r#"if [ "$HAS_DIR" = "1" ]; then "#,
    r#"if [ ! -L "$LEASE_DIR/daemon.pid" ] && [ -f "$LEASE_DIR/daemon.pid" ]; then "#,
    r#"PID=$(cat "$LEASE_DIR/daemon.pid" 2>/dev/null || true); "#,
    r#"case "$PID" in ""|0*|1|*[!0-9]*) PID="" ;; esac; "#,
    r#"if [ -n "$PID" ]; then "#,
    r#"EXPECTED_START=""; "#,
    r#"if [ ! -L "$LEASE_DIR/daemon.start" ] && [ -s "$LEASE_DIR/daemon.start" ]; then EXPECTED_START=$(cat "$LEASE_DIR/daemon.start" 2>/dev/null || true); fi; "#,
    r#"proc_start() { P="$1"; if [ -r "/proc/$P/stat" ]; then STAT=$(cat "/proc/$P/stat" 2>/dev/null || true); REST=${STAT##*) }; if [ -n "$REST" ] && [ "$REST" != "$STAT" ]; then set -f; set -- $REST; set +f; if [ $# -ge 20 ]; then shift 19; echo "proc:$1"; return 0; fi; fi; fi; LS=$(LC_ALL=C TZ=UTC ps -o lstart= -p "$P" 2>/dev/null || true); if [ -n "$LS" ]; then echo "ps:$LS"; fi; }; "#,
    r#"pid_alive() { P="$1"; kill -0 "$P" 2>/dev/null || return 1; if [ -r "/proc/$P/stat" ]; then STAT=$(cat "/proc/$P/stat" 2>/dev/null || true); REST=${STAT##*) }; case "$REST" in ""|Z*|X*) return 1 ;; esac; else PS_ST=$(ps -o state= -p "$P" 2>/dev/null || ps -o stat= -p "$P" 2>/dev/null || true); PS_ST=$(printf "%s" "$PS_ST" | tr -d " "); case "$PS_ST" in Z*|X*) return 1 ;; esac; fi; return 0; }; "#,
    r#"matches_pid() { "#,
    r#"ARGS=$(ps -ww -o args= -p "$PID" 2>/dev/null || ps -o args= -p "$PID" 2>/dev/null || true); "#,
    r#"case "$ARGS" in *"$LEASE_DIR/identity"*) : ;; *) return 1 ;; esac; "#,
    r#"if [ -n "$EXPECTED_START" ]; then "#,
    r#"LIVE_START=$(proc_start "$PID" || true); "#,
    r#"[ "$LIVE_START" = "$EXPECTED_START" ] || return 1; "#,
    r#"fi; return 0; }; "#,
    r#"sig_target() { if [ "$MODE" = "detached-pgrp" ]; then PG=$(ps -o pgid= -p "$PID" 2>/dev/null | tr -d " " || true); if [ "$PG" = "$PID" ]; then echo "-$PID"; return 0; fi; fi; echo "$PID"; }; "#,
    r#"if matches_pid; then "#,
    r#"T=$(sig_target); kill -TERM -- "$T" 2>/dev/null || true; "#,
    r#"I=0; while [ "$I" -lt 12 ]; do "#,
    r#"if ! pid_alive "$PID"; then break; fi; "#,
    r#"sleep 1; I=$((I + 1)); done; "#,
    r#"if pid_alive "$PID" && matches_pid; then "#,
    r#"T=$(sig_target); kill -KILL -- "$T" 2>/dev/null || true; "#,
    r#"if [ "$T" != "$PID" ]; then kill -KILL "$PID" 2>/dev/null || true; fi; "#,
    r#"I=0; while [ "$I" -lt 5 ]; do "#,
    r#"if ! pid_alive "$PID"; then break; fi; "#,
    r#"sleep 1; I=$((I + 1)); done; "#,
    r#"if pid_alive "$PID" && matches_pid; then exit 4; fi; "#,
    r#"fi; fi; fi; fi; "#,
    r#"rm -rf "$LEASE_DIR"; "#,
    r#"fi; exit 0"#,
);

/// Single-line POSIX `/bin/sh` list body (zero `'`, `\n`, `\r`, or `\` characters).
pub(crate) const LIST_SCRIPT: &str = concat!(
    r#"set -eu; export LC_ALL=C TZ=UTC; BASE_DIR="$1"; USE_SYSTEMD_RUN="$2"; "#,
    r#"if [ -L "$BASE_DIR" ]; then exit 2; fi; "#,
    r#"if [ -d "$BASE_DIR" ]; then "#,
    r#"for entry in "$BASE_DIR"/mochiba-*; do "#,
    r#"[ ! -L "$entry" ] && [ -d "$entry" ] && [ ! -L "$entry/lease.id" ] && [ -f "$entry/lease.id" ] || continue; "#,
    r#"basename "$entry"; done; "#,
    r#"fi; "#,
    r#"if [ "$USE_SYSTEMD_RUN" = "1" ] && command -v systemctl >/dev/null 2>&1; then "#,
    r#"systemctl --user list-units --plain --all --no-legend --no-pager "mochiba-*.service" 2>/dev/null | while read -r unit _; do "#,
    r#"[ -n "$unit" ] || continue; NAME=${unit%.service}; "#,
    r#"WD=$(systemctl --user show -p WorkingDirectory --value "$unit" 2>/dev/null || true); "#,
    r#"if [ "$WD" = "$BASE_DIR/$NAME" ]; then echo "$NAME"; fi; "#,
    r#"done || true; "#,
    r#"fi"#,
);

/// Build remote shell command invoking `PROVISION_SCRIPT` with validated arguments.
pub(crate) fn build_provision_command(config: &SshDeployConfig, id: Uuid) -> String {
    let base_dir = config.remote_base_dir.display();
    let machine_name = Bootstrap::machine_name(id);
    let gatehouse_bin = config.remote_gatehouse_bin.display();
    let systemd_flag = u8::from(config.use_systemd_run);
    format!(
        "/bin/sh -c '{PROVISION_SCRIPT}' _ {base_dir} {machine_name} {gatehouse_bin} {systemd_flag}"
    )
}

/// Build remote shell command invoking `DESTROY_SCRIPT` with validated arguments.
pub(crate) fn build_destroy_command(config: &SshDeployConfig, id: Uuid) -> String {
    let base_dir = config.remote_base_dir.display();
    let machine_name = Bootstrap::machine_name(id);
    format!("/bin/sh -c '{DESTROY_SCRIPT}' _ {base_dir} {machine_name}")
}

/// Build remote shell command invoking `LIST_SCRIPT` with validated arguments.
pub(crate) fn build_list_command(config: &SshDeployConfig) -> String {
    let base_dir = config.remote_base_dir.display();
    let systemd_flag = u8::from(config.use_systemd_run);
    format!("/bin/sh -c '{LIST_SCRIPT}' _ {base_dir} {systemd_flag}")
}
