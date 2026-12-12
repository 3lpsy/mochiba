use super::{
    engine::{Engine, ensure_docker_engine, pinned_reference},
    request::{Outcome, Request, Results},
};
use serde_json::json;

fn request(field: &str, replacement: serde_json::Value) -> Result<Request, String> {
    let mut value = json!({
        "schema": 1,
        "bundle_root": "/work/source/__forge_ci_bundle",
        "work_root": "/work/state/harness",
        "results_path": "/work/state/harness/results.json",
        "inventory": ["docker", "podman"],
    });
    if !field.is_empty() {
        value[field] = replacement;
    }
    Request::parse(&serde_json::to_vec(&value).unwrap())
}

#[test]
fn the_bundle_harness_request_is_admitted() {
    let request = request("", json!(null)).unwrap();
    assert_eq!(request.inventory, ["docker", "podman"]);
    assert_eq!(request.work_root.to_str(), Some("/work/state/harness"));
}

#[test]
fn malformed_requests_are_refused() {
    for (field, replacement) in [
        ("schema", json!(2)),
        ("extra", json!(true)),
        ("bundle_root", json!("bundle")),
        ("work_root", json!("work")),
        ("results_path", json!("/work/state/harness/../results.json")),
        ("results_path", json!("/work/results.json")),
        ("results_path", json!("/work/state/harness/a/results.json")),
        ("inventory", json!([])),
        ("inventory", json!(["docker", "lxc"])),
        ("inventory", json!(["podman", "podman"])),
    ] {
        assert!(
            request(field, replacement.clone()).is_err(),
            "{field}={replacement} was admitted"
        );
    }
}

#[test]
fn results_pass_only_when_every_case_passed_and_cleaned() {
    let passed = Outcome {
        is_passed: true,
        is_cleaned: true,
    };
    let results = Results::new(&[("docker".into(), passed), ("podman".into(), passed)]);
    assert!(results.is_success());
    assert_eq!(
        serde_json::to_value(&results).unwrap(),
        json!({"schema": 1, "cases": [{"id": "docker", "status": "passed"}, {"id": "podman", "status": "passed"}], "is_cleanup_complete": true})
    );
    for outcome in [
        Outcome {
            is_passed: false,
            is_cleaned: true,
        },
        Outcome {
            is_passed: true,
            is_cleaned: false,
        },
    ] {
        let results = Results::new(&[("docker".into(), outcome), ("podman".into(), passed)]);
        let value = serde_json::to_value(&results).unwrap();
        assert!(!results.is_success());
        assert_eq!(value["cases"][0]["status"], "failed");
        assert_eq!(value["is_cleanup_complete"], outcome.is_cleaned);
    }
}

#[test]
fn results_are_written_once() {
    let directory =
        std::env::temp_dir().join(format!("orch-engine-harness-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("results.json");
    let _ = std::fs::remove_file(&path);
    let results = Results::new(&[]);
    results.write(&path).unwrap();
    assert!(results.write(&path).is_err());
    std::fs::remove_dir_all(&directory).unwrap();
}

#[test]
fn only_docker_engine_qualifies_the_docker_case() {
    assert!(
        ensure_docker_engine(r#"[{"Name":"Engine","Version":"29.0.0"},{"Name":"containerd"}]"#)
            .is_ok()
    );
    for report in [
        r#"[{"Name":"Podman Engine","Version":"5.6.0"}]"#,
        r#"[{"Name":"Engine"},{"Name":"Podman Engine"}]"#,
        r#"[{"Name":"containerd"}]"#,
        "null",
        "",
    ] {
        assert!(ensure_docker_engine(report).is_err(), "{report} qualified");
    }
}

#[test]
fn the_fixture_is_referenced_by_its_recorded_digest() {
    let digest = "a".repeat(64);
    let report = format!(r#"["other/name@sha256:{digest}","localhost/fixture@sha256:{digest}"]"#);
    assert_eq!(
        pinned_reference("localhost/fixture", &report).unwrap(),
        format!("localhost/fixture@sha256:{digest}")
    );
    for report in [
        "[]".to_owned(),
        format!(r#"["localhost/fixture-two@sha256:{digest}"]"#),
        format!(r#"["localhost/fixture@sha256:{}"]"#, "A".repeat(64)),
        r#"["localhost/fixture@sha256:abc"]"#.to_owned(),
        "not json".to_owned(),
    ] {
        assert!(
            pinned_reference("localhost/fixture", &report).is_err(),
            "{report}"
        );
    }
}

#[test]
fn engines_are_named_cases() {
    for name in ["docker", "podman"] {
        assert_eq!(Engine::parse(name).map(Engine::name), Some(name));
    }
    assert_eq!(Engine::parse("harness"), None);
}
