use crate::{
    EnforcementScope, EnsureValid, ExecutionMechanism, HarnessIdentityMode,
    MAX_RUNTIME_LIMITATION_BYTES, MAX_RUNTIME_LIMITATIONS, NetworkAccess, RuntimeBackend,
    RuntimeConstraints, RuntimePlacement, RuntimeReport,
};

#[test]
fn policy_references_are_bounded_and_versioned() {
    for (id, revision) in [("../secret", 1), ("policy", 0), ("", 1)] {
        let constraints = RuntimeConstraints {
            network: NetworkAccess::Policy {
                id: id.into(),
                revision,
            },
            ..RuntimeConstraints::default()
        };
        assert!(constraints.ensure_valid().is_err());
    }
    assert!(serde_json::from_str::<RuntimeConstraints>(r#"{"unknown":true}"#).is_err());
}

#[test]
fn runtime_report_defaults_round_trip_and_validate_bounds() {
    let empty: RuntimeReport = serde_json::from_str("{}").unwrap();
    assert_eq!(empty, RuntimeReport::default());
    empty.ensure_valid().unwrap();

    let report = RuntimeReport {
        placement: Some(RuntimePlacement::SharedContainer),
        mechanism: Some(ExecutionMechanism::from(RuntimeBackend::Local)),
        identity_mode: Some(HarnessIdentityMode::CurrentUser),
        enforcement_scope: Some(EnforcementScope::None),
        limitations: vec![
            "Shared container placement does not isolate sessions from the orchestrator.".into(),
        ],
    };
    report.ensure_valid().unwrap();
    let encoded = serde_json::to_string(&report).unwrap();
    let decoded: RuntimeReport = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, report);

    let too_many = RuntimeReport {
        limitations: vec!["note".into(); MAX_RUNTIME_LIMITATIONS + 1],
        ..RuntimeReport::default()
    };
    assert!(too_many.ensure_valid().is_err());

    let too_long = RuntimeReport {
        limitations: vec!["x".repeat(MAX_RUNTIME_LIMITATION_BYTES + 1)],
        ..RuntimeReport::default()
    };
    assert!(too_long.ensure_valid().is_err());

    for invalid in ["", "   ", "line1\nline2", "bad\0note"] {
        let bad = RuntimeReport {
            limitations: vec![invalid.into()],
            ..RuntimeReport::default()
        };
        assert!(bad.ensure_valid().is_err());
    }
    assert!(serde_json::from_str::<RuntimeReport>(r#"{"unknown":true}"#).is_err());
}

#[test]
fn kubernetes_backend_maps_to_kubernetes_pod_mechanism() {
    assert_eq!(
        ExecutionMechanism::from(RuntimeBackend::Kubernetes),
        ExecutionMechanism::KubernetesPod
    );
    assert!(!RuntimeBackend::Kubernetes.is_guest_or_local_process());
    assert_eq!(
        serde_json::to_string(&RuntimeBackend::Kubernetes).unwrap(),
        "\"kubernetes\""
    );
    assert_eq!(
        serde_json::to_string(&ExecutionMechanism::KubernetesPod).unwrap(),
        "\"kubernetes_pod\""
    );
}

#[test]
fn firecracker_backend_mechanism_and_execution_target_validate() {
    use crate::ExecutionTarget;

    assert_eq!(
        ExecutionMechanism::from(RuntimeBackend::Firecracker),
        ExecutionMechanism::FirecrackerVm
    );
    assert!(!RuntimeBackend::Firecracker.is_guest_or_local_process());

    let byo = ExecutionTarget::Firecracker {
        image: None,
        uid: 1000,
        gid: 1000,
    };
    byo.ensure_valid().unwrap();
    assert_eq!(byo.grant_name(), "firecracker");
    assert!(ExecutionTarget::GRANT_NAMES.contains(&"firecracker"));

    let oci = ExecutionTarget::Firecracker {
        image: Some(format!("registry.example/agent@sha256:{}", "a".repeat(64))),
        uid: 1000,
        gid: 1000,
    };
    oci.ensure_valid().unwrap();

    let unpinned = ExecutionTarget::Firecracker {
        image: Some("registry.example/agent:latest".to_owned()),
        uid: 1000,
        gid: 1000,
    };
    assert!(unpinned.ensure_valid().is_err());
}

#[test]
fn bwrap_backend_mechanism_and_execution_target_round_trip() {
    use crate::ExecutionTarget;

    assert_eq!(
        ExecutionMechanism::from(RuntimeBackend::Bwrap),
        ExecutionMechanism::BwrapSandbox
    );
    assert!(!RuntimeBackend::Bwrap.is_guest_or_local_process());
    assert_eq!(
        serde_json::to_string(&RuntimeBackend::Bwrap).unwrap(),
        "\"bwrap\""
    );
    assert_eq!(
        serde_json::from_str::<RuntimeBackend>("\"bwrap\"").unwrap(),
        RuntimeBackend::Bwrap
    );
    assert_eq!(
        serde_json::to_string(&ExecutionMechanism::BwrapSandbox).unwrap(),
        "\"bwrap_sandbox\""
    );
    assert_eq!(
        serde_json::from_str::<ExecutionMechanism>("\"bwrap_sandbox\"").unwrap(),
        ExecutionMechanism::BwrapSandbox
    );

    let target = ExecutionTarget::Bwrap;
    target.ensure_valid().unwrap();
    assert_eq!(target.grant_name(), "bwrap");
    assert!(ExecutionTarget::GRANT_NAMES.contains(&"bwrap"));
    assert!(!target.is_worker_identity());
    assert!(!target.is_guest_or_local_process());
    assert!(target.is_staged_git_workspace_supported());
    let encoded = serde_json::to_string(&target).unwrap();
    assert_eq!(encoded, r#"{"type":"bwrap"}"#);
    assert_eq!(
        serde_json::from_str::<ExecutionTarget>(&encoded).unwrap(),
        target
    );
}
