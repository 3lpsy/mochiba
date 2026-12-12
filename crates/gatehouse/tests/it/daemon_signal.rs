#![cfg(unix)]
use std::{io::Write, os::unix::fs::PermissionsExt, time::Duration};
use tokio::io::AsyncBufReadExt;

#[tokio::test]
async fn standalone_daemon_term_and_interrupt_drain_the_opted_in_exporter() {
    for signal in ["-TERM", "-INT"] {
        let directory = tempfile::tempdir().unwrap();
        let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        for (name, contents) in [
            ("ca.pem", cert.cert.pem()),
            ("client.pem", cert.cert.pem()),
            ("client.key", cert.signing_key.serialize_pem()),
        ] {
            let path = directory.path().join(name);
            let mut file = std::fs::File::create(&path).unwrap();
            file.set_permissions(std::fs::Permissions::from_mode(0o600))
                .unwrap();
            file.write_all(contents.as_bytes()).unwrap();
        }
        let workspace = directory.path().join("workspace");
        std::fs::create_dir(&workspace).unwrap();
        let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_gatehouse"))
            .env_clear()
            .current_dir(directory.path())
            .env("ORCH_TRACING_ENABLED", "true")
            .env("ORCH_TRACING_ENDPOINT", "https://127.0.0.1:1/v1/traces")
            .env("ORCH_TRACING_SAMPLE_RATE", "0")
            .env("ORCH_LOG_FORMAT", "json")
            .args(["orchestrator", "--data-dir"])
            .arg(directory.path().join("state"))
            .arg("--session-home-root")
            .arg(directory.path().join("sessions"))
            .arg("--allowed-workspace-root")
            .arg(&workspace)
            .args([
                "daemon",
                "--endpoint",
                "https://localhost:1",
                "--orchestrator-id",
                "signal-fixture",
                "--profile-id",
            ])
            .arg(gatehouse_wire::ProfileId::new().to_string())
            .arg("--server-ca")
            .arg(directory.path().join("ca.pem"))
            .arg("--client-certificate")
            .arg(directory.path().join("client.pem"))
            .arg("--client-key")
            .arg(directory.path().join("client.key"))
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut lines = tokio::io::BufReader::new(child.stdout.take().unwrap()).lines();
        let result = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let line = lines
                    .next_line()
                    .await
                    .unwrap()
                    .ok_or("daemon exited before control startup")?;
                if line.contains("control loop starting") {
                    break;
                }
            }
            let status = tokio::process::Command::new("kill")
                .args([signal, &child.id().unwrap().to_string()])
                .status()
                .await
                .unwrap();
            assert!(status.success());
            let mut stopped = false;
            while let Some(line) = lines.next_line().await.unwrap() {
                stopped |= line.contains("Telemetry stopped");
            }
            let status = child.wait().await.unwrap();
            if !status.success() || !stopped {
                return Err("daemon bypassed telemetry drain");
            }
            Ok(())
        })
        .await;
        if !matches!(result, Ok(Ok(()))) {
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
        result
            .expect("daemon signal cleanup exceeded deadline")
            .unwrap();
    }
}
