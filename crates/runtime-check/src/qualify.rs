//! Opt-in live qualification cases that invoke the compiled `gatehouse` CLI binary directly.
use std::fs::DirBuilder;
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;
use std::process::Command;

use serde_json::Value;

use crate::Outcome;
use crate::http::Http;
use crate::run::Context;
use crate::server::{Server, restore_writable_state};

const ENV_POSTGRES_URL: &str = "MOCHIBA_QUALIFY_POSTGRES_URL";
const ENV_RUNTIMES: &str = "MOCHIBA_QUALIFY_RUNTIMES";
const ENV_REQUIRED: &str = "MOCHIBA_QUALIFY_REQUIRED";
const ENV_ORCH_CONFIG: &str = "MOCHIBA_QUALIFY_ORCH_CONFIG";
const ENV_PROBE_HARNESS: &str = "MOCHIBA_QUALIFY_PROBE_HARNESS";

fn is_qualification_required() -> bool {
    std::env::var(ENV_REQUIRED).is_ok_and(|value| value.trim() == "1")
}

/// Start `gatehouse server run` against `MOCHIBA_QUALIFY_POSTGRES_URL` and verify `/health` + `/ready`.
pub async fn postgres(context: &Context<'_>) -> Outcome {
    let url = match std::env::var(ENV_POSTGRES_URL) {
        Ok(value) if !value.trim().is_empty() => value.trim().to_owned(),
        _ if is_qualification_required() => {
            return Err(format!(
                "{ENV_POSTGRES_URL} must be set when {ENV_REQUIRED}=1"
            ));
        }
        _ => return Ok(()),
    };
    if !(url.starts_with("postgres://") || url.starts_with("postgresql://")) {
        return Err(format!("{ENV_POSTGRES_URL} must be a PostgreSQL URL"));
    }

    let state = context.request.work_root.join("qualify-postgres");
    DirBuilder::new()
        .mode(0o700)
        .create(&state)
        .map_err(|e| format!("cannot create postgres qualification state: {e}"))?;
    let outcome = run_postgres_server(
        &context.request.executable(),
        &state,
        context.request.image_web_dir().as_deref(),
        &url,
    )
    .await;
    restore_writable_state(&state);
    let _ = std::fs::remove_dir_all(&state);
    outcome
}

async fn run_postgres_server(
    executable: &Path,
    state: &Path,
    image_web_dir: Option<&Path>,
    postgres_url: &str,
) -> Outcome {
    let mut server =
        Server::start_with_database_url(executable, state, image_web_dir, Some(postgres_url))?;
    let http = Http::new(&server.base)?;
    let check = async {
        server.ready(&http).await?;
        for route in ["/health", "/ready"] {
            let reply = http.ok(route).await?;
            let payload: Value = serde_json::from_slice(&reply.body)
                .map_err(|e| format!("postgres GET {route}: invalid JSON: {e}"))?;
            if payload.get("ready").and_then(Value::as_bool) != Some(true) {
                return Err(format!("postgres GET {route} did not report ready=true"));
            }
        }
        Ok(())
    }
    .await;
    let stopped = server.stop().await;
    check.and(stopped)
}

/// Invoke `gatehouse orch capabilities` (and optional `probe`) and verify the JSON report.
pub fn runtimes(context: &Context<'_>) -> Outcome {
    let selected = match std::env::var(ENV_RUNTIMES) {
        Ok(value) if !value.trim().is_empty() => value.trim().to_owned(),
        _ if is_qualification_required() => {
            return Err(format!("{ENV_RUNTIMES} must be set when {ENV_REQUIRED}=1"));
        }
        _ => return Ok(()),
    };
    let config_path = std::env::var(ENV_ORCH_CONFIG)
        .ok()
        .filter(|value| !value.trim().is_empty());
    let probe_harness = std::env::var(ENV_PROBE_HARNESS)
        .ok()
        .filter(|value| !value.trim().is_empty());
    verify_runtime_cli(
        &context.request.executable(),
        &selected,
        config_path.as_deref(),
        probe_harness.as_deref(),
    )
}

pub(crate) fn verify_runtime_cli(
    executable: &Path,
    selected_runtimes: &str,
    config_path: Option<&str>,
    probe_harness: Option<&str>,
) -> Outcome {
    let allowed: Vec<&str> = selected_runtimes
        .split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .collect();
    if allowed.is_empty() {
        return Err("runtime qualification list must not be empty".into());
    }
    let mut cmd = Command::new(executable);
    cmd.arg("orch");
    if let Some(cfg) = config_path {
        cmd.args(["--config", cfg]);
    }
    cmd.arg("capabilities");
    let output = cmd
        .output()
        .map_err(|e| format!("failed to run gatehouse orch capabilities: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "gatehouse orch capabilities exited with {}",
            output.status
        ));
    }
    let report: Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("gatehouse orch capabilities returned invalid JSON: {e}"))?;
    validate_capabilities_json(&report, &allowed)?;

    if let Some(harness) = probe_harness {
        let mut probe_cmd = Command::new(executable);
        probe_cmd.arg("orch");
        if let Some(cfg) = config_path {
            probe_cmd.args(["--config", cfg]);
        }
        probe_cmd.args(["probe", "--harness", harness]);
        let probe_out = probe_cmd
            .output()
            .map_err(|e| format!("failed to run gatehouse orch probe: {e}"))?;
        if !probe_out.status.success() {
            return Err(format!(
                "gatehouse orch probe exited with {}",
                probe_out.status
            ));
        }
        let probe_json: Value = serde_json::from_slice(&probe_out.stdout)
            .map_err(|e| format!("gatehouse orch probe returned invalid JSON: {e}"))?;
        if probe_json.get("harness").and_then(Value::as_str) != Some(harness) {
            return Err("gatehouse orch probe reported unexpected harness".into());
        }
    }
    Ok(())
}

pub(crate) fn validate_capabilities_json(report: &Value, allowed: &[&str]) -> Outcome {
    let runtime = report
        .get("runtime")
        .and_then(Value::as_str)
        .ok_or("capabilities report missing runtime field")?;
    if !allowed.contains(&"all") && !allowed.contains(&runtime) {
        return Err(format!(
            "capabilities reported runtime '{runtime}', expected one of {allowed:?}"
        ));
    }
    if report.get("is_simulated").and_then(Value::as_bool) != Some(false) {
        return Err("capabilities report must set is_simulated=false".into());
    }
    if !report.get("capabilities").is_some_and(Value::is_array) {
        return Err("capabilities report missing capabilities array".into());
    }
    if !report.get("runtime_report").is_some_and(Value::is_object) {
        return Err("capabilities report missing runtime_report object".into());
    }
    Ok(())
}
