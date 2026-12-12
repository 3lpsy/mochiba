use std::process::Command;

use uuid::Uuid;

use crate::{Bootstrap, DeployError};

fn sample_bootstrap() -> Bootstrap {
    Bootstrap {
        endpoint: "https://gatehouse.example.invalid".to_owned(),
        server_ca: "-----BEGIN CERTIFICATE-----\nTEST\n-----END CERTIFICATE-----\n".to_owned(),
        token: "secret-bootstrap-token-not-embedded-in-init".to_owned(),
        orchestrator_config: "[orchestrator]\nbackend = \"local\"\n".to_owned(),
    }
}

#[test]
fn parse_machine_name_accepts_only_canonical_mochiba_uuids() {
    let id = Uuid::now_v7();
    let canonical = Bootstrap::machine_name(id);
    assert_eq!(Bootstrap::parse_machine_name(&canonical), Some(id));
    assert_eq!(
        Bootstrap::parse_machine_name(&canonical.to_ascii_uppercase()),
        None
    );
    assert_eq!(
        Bootstrap::parse_machine_name(&format!("mochiba-{}", id.simple())),
        None
    );
    assert_eq!(Bootstrap::parse_machine_name("other-name"), None);
    assert_eq!(Bootstrap::parse_machine_name("mochiba-not-a-uuid"), None);
}

#[test]
fn oci_init_script_validates_state_dir_and_endpoint() {
    let bootstrap = sample_bootstrap();
    let id = Uuid::now_v7();

    for invalid_dir in [
        "",
        "/",
        "var/lib/mochiba",
        "/var/lib/mochiba/",
        "/var//lib/mochiba",
        "/var/lib/../mochiba",
        "/var/lib/mochiba;id",
        "/var/lib/mochiba $(id)",
        "/var/lib/mochiba.d",
    ] {
        assert!(
            matches!(
                bootstrap.oci_init_script(id, invalid_dir),
                Err(DeployError::Invalid)
            ),
            "expected rejection for {invalid_dir:?}"
        );
    }

    let mut bad_endpoint = sample_bootstrap();
    bad_endpoint.endpoint = "https://example.invalid\nrm -rf /".to_owned();
    assert!(matches!(
        bad_endpoint.oci_init_script(id, "/var/lib/mochiba-worker"),
        Err(DeployError::Invalid)
    ));
}

#[test]
fn oci_init_script_sets_permissions_drops_privs_and_escapes_endpoint() {
    let mut bootstrap = sample_bootstrap();
    bootstrap.endpoint = "https://example.invalid/'$(id)'".to_owned();
    let id = Uuid::now_v7();
    let script = bootstrap
        .oci_init_script(id, "/var/lib/mochiba-worker")
        .unwrap();

    assert!(script.starts_with("#!/bin/sh\n"));
    assert!(script.contains("STATE_DIR='/var/lib/mochiba-worker'"));
    assert!(script.contains("ENDPOINT='https://example.invalid/'\\''$(id)'\\'''"));
    assert!(script.contains("chown -R 10001:10001 /var/lib/mochiba/bootstrap \"$STATE_DIR\""));
    assert!(script.contains(
        "chmod 0700 /var/lib/mochiba/bootstrap \"$STATE_DIR\" \"$STATE_DIR/workspaces\" \"$STATE_DIR/identity\""
    ));
    assert!(script.contains(
        "chmod 0400 /var/lib/mochiba/bootstrap/token /var/lib/mochiba/bootstrap/ca.pem /var/lib/mochiba/bootstrap/worker.toml"
    ));
    assert!(script.contains("setpriv --reuid=10001 --regid=10001 --clear-groups --no-new-privs"));
    assert!(script.contains("rm -f /var/lib/mochiba/bootstrap/token"));
    assert!(script.contains("udhcpc -i eth0 -n -q"));
    assert!(script.contains("/proc/net/pnp"));
    assert!(!script.contains(&bootstrap.token));

    // Verify the generated script parses cleanly under /bin/sh -n.
    let status = Command::new("/bin/sh")
        .arg("-n")
        .arg("-c")
        .arg(&script)
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn cloud_config_validates_endpoint_guards_enroll_and_deletes_token() {
    let id = Uuid::now_v7();
    for bad in [
        "",
        "https://example.invalid\nExecStart=/bin/sh",
        "https://example.invalid --extra",
        "https://example.invalid/%n",
        "https://example.invalid/'quoted'",
    ] {
        let mut bootstrap = sample_bootstrap();
        bootstrap.endpoint = bad.to_owned();
        assert!(
            matches!(bootstrap.cloud_config(id), Err(DeployError::Invalid)),
            "expected cloud_config rejection for {bad:?}"
        );
    }

    let bootstrap = sample_bootstrap();
    let cloud_config = bootstrap.cloud_config(id).unwrap();
    assert!(cloud_config.starts_with("#cloud-config\n"));
    let json_body: serde_json::Value =
        serde_json::from_str(cloud_config.strip_prefix("#cloud-config\n").unwrap()).unwrap();
    let unit_b64 = json_body["write_files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == "/etc/systemd/system/mochiba-worker.service")
        .unwrap()["content"]
        .as_str()
        .unwrap();
    let unit = String::from_utf8(
        base64::Engine::decode(&base64::engine::general_purpose::STANDARD, unit_b64).unwrap(),
    )
    .unwrap();
    assert!(unit.contains("/var/lib/mochiba-worker/identity/identity.json"));
    assert!(unit.contains("rm -f /var/lib/mochiba/bootstrap/token"));
    assert!(unit.contains(&bootstrap.endpoint));
}
