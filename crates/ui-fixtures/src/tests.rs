use std::collections::BTreeSet;

use crate::{
    CLOCK_EPOCH_MS, SAMPLE_ACCOUNT_ID, SAMPLE_SESSION_ID, SAMPLE_WORKFLOW_ID, SAMPLE_WORKSPACE_ID,
    SCHEMA_VERSION, bundle, scenario, scenario_names,
};

#[test]
fn bundle_declares_schema_v1_and_all_named_scenarios() {
    let full = bundle().expect("fixture bundle serializes cleanly");
    assert_eq!(full.schema_version, SCHEMA_VERSION);
    assert_eq!(full.base_path, "/");

    let expected: BTreeSet<&str> = scenario_names().iter().copied().collect();
    let actual: BTreeSet<&str> = full.scenarios.keys().map(String::as_str).collect();
    assert_eq!(actual, expected);
    assert!(expected.contains("default"));
    assert!(expected.contains("empty"));
    assert!(expected.contains("signed-out"));
    assert!(expected.contains("error"));
    assert!(expected.contains("auth-error"));
    assert!(expected.contains("light"));
    assert!(expected.contains("running"));
    assert!(expected.contains("approval"));
    assert!(expected.contains("files"));
    assert!(expected.contains("files-readonly"));
    assert!(expected.contains("files-error"));
}

#[test]
fn all_scenarios_serialize_deterministically_and_have_valid_routes() {
    let first = serde_json::to_string(&bundle().expect("first bundle")).expect("serialize first");
    let second =
        serde_json::to_string(&bundle().expect("second bundle")).expect("serialize second");
    assert_eq!(first, second, "fixture output must be deterministic");

    for name in scenario_names() {
        let entry = scenario(name)
            .expect("scenario builds")
            .expect("scenario exists");
        assert_eq!(entry.clock_epoch_ms, CLOCK_EPOCH_MS);
        assert!(
            !entry.routes.is_empty(),
            "scenario '{name}' must define routes"
        );
        for route in &entry.routes {
            assert!(
                route.path.starts_with("/api/v1/"),
                "route '{}' in scenario '{name}' must start with /api/v1/",
                route.path
            );
            assert!(
                matches!(
                    route.method.as_str(),
                    "GET" | "POST" | "PUT" | "PATCH" | "DELETE"
                ),
                "unexpected method '{}' in scenario '{name}'",
                route.method
            );
        }
    }
}

#[test]
fn default_scenario_covers_workbench_panels_and_settings_endpoints() {
    let entry = scenario("default")
        .expect("default scenario builds")
        .expect("default exists");
    let routes: BTreeSet<(String, String)> = entry
        .routes
        .iter()
        .map(|route| (route.method.clone(), route.path.clone()))
        .collect();

    for (method, expected) in [
        ("GET", "/api/v1/browser/config".to_owned()),
        ("GET", "/api/v1/browser/me".to_owned()),
        ("GET", "/api/v1/browser/voice".to_owned()),
        ("GET", "/api/v1/me/account".to_owned()),
        ("GET", "/api/v1/me/preferences".to_owned()),
        ("GET", "/api/v1/me/notifications".to_owned()),
        ("GET", "/api/v1/me/thread-search".to_owned()),
        ("GET", "/api/v1/catalog/profiles".to_owned()),
        ("GET", "/api/v1/catalog/machines".to_owned()),
        ("GET", "/api/v1/catalog/sessions".to_owned()),
        ("GET", "/api/v1/catalog/users".to_owned()),
        ("GET", format!("/api/v1/sessions/{SAMPLE_SESSION_ID}")),
        (
            "GET",
            format!("/api/v1/sessions/{SAMPLE_SESSION_ID}/messages"),
        ),
        (
            "GET",
            format!("/api/v1/sessions/{SAMPLE_SESSION_ID}/events"),
        ),
        (
            "GET",
            format!("/api/v1/sessions/{SAMPLE_SESSION_ID}/conversation"),
        ),
        (
            "GET",
            format!("/api/v1/sessions/{SAMPLE_SESSION_ID}/checkpoints"),
        ),
        (
            "GET",
            format!("/api/v1/sessions/{SAMPLE_SESSION_ID}/delegations"),
        ),
        (
            "GET",
            format!("/api/v1/sessions/{SAMPLE_SESSION_ID}/followups"),
        ),
        ("GET", format!("/api/v1/sessions/{SAMPLE_SESSION_ID}/goal")),
        (
            "GET",
            format!("/api/v1/sessions/{SAMPLE_SESSION_ID}/usage/summary"),
        ),
        (
            "POST",
            format!("/api/v1/sessions/{SAMPLE_SESSION_ID}/filesystem"),
        ),
        (
            "POST",
            format!("/api/v1/sessions/{SAMPLE_SESSION_ID}/terminals"),
        ),
        (
            "GET",
            format!("/api/v1/sessions/{SAMPLE_SESSION_ID}/terminals/*"),
        ),
        ("GET", "/api/v1/workspaces".to_owned()),
        (
            "GET",
            format!("/api/v1/workspaces/{SAMPLE_WORKSPACE_ID}/support"),
        ),
        (
            "GET",
            format!("/api/v1/workspaces/{SAMPLE_WORKSPACE_ID}/placement"),
        ),
        ("GET", "/api/v1/providers".to_owned()),
        ("GET", "/api/v1/provider-accounts".to_owned()),
        (
            "GET",
            format!("/api/v1/provider-accounts/{SAMPLE_ACCOUNT_ID}/models"),
        ),
        ("GET", "/api/v1/secret-sources".to_owned()),
        ("GET", "/api/v1/credentials".to_owned()),
        ("GET", "/api/v1/teams".to_owned()),
        ("GET", "/api/v1/tokens".to_owned()),
        ("GET", "/api/v1/skills".to_owned()),
        ("GET", "/api/v1/workflows/enabled".to_owned()),
        ("GET", "/api/v1/workflows".to_owned()),
        (
            "GET",
            format!("/api/v1/workflows/{SAMPLE_WORKFLOW_ID}/runs"),
        ),
        ("GET", "/api/v1/worker-templates".to_owned()),
        ("GET", "/api/v1/worker-leases".to_owned()),
        ("GET", "/api/v1/network/policies".to_owned()),
        ("GET", "/api/v1/network/tunnels".to_owned()),
        ("GET", "/api/v1/ratecards".to_owned()),
    ] {
        assert!(
            routes.contains(&(method.to_owned(), expected.clone())),
            "default scenario missing route {method} {expected}"
        );
    }
}

#[test]
fn signed_out_and_error_scenarios_return_expected_statuses() {
    let signed_out = scenario("signed-out")
        .expect("signed-out builds")
        .expect("signed-out exists");
    let me = signed_out
        .routes
        .iter()
        .find(|route| route.path == "/api/v1/browser/me")
        .expect("signed-out defines /api/v1/browser/me");
    assert_eq!(me.status, 401);

    let auth_error = scenario("auth-error")
        .expect("auth-error builds")
        .expect("auth-error exists");
    let auth_me = auth_error
        .routes
        .iter()
        .find(|route| route.path == "/api/v1/browser/me")
        .expect("auth-error defines /api/v1/browser/me");
    assert_eq!(auth_me.status, 503);

    let light = scenario("light")
        .expect("light builds")
        .expect("light exists");
    assert_eq!(
        light
            .local_storage
            .get("mochiba.appearance")
            .map(String::as_str),
        Some(r#"{"mode":"light","colors":{}}"#)
    );
}

#[test]
fn all_session_events_pass_wire_validation() {
    use gatehouse_wire::EnsureValid;
    for event in crate::data::session_events()
        .into_iter()
        .chain(crate::data::ended_session_events())
        .chain(crate::data::running_session_events())
        .chain(crate::data::approval_session_events())
        .chain(crate::data::session_rich_events())
    {
        event
            .ensure_valid()
            .unwrap_or_else(|err| panic!("invalid fixture event seq {}: {err:?}", event.sequence));
    }
}

#[test]
fn route_body_contains_serializes_only_when_set() {
    let plain = crate::Route::get_ok("/api/v1/browser/config", &true).expect("plain route");
    let plain_json = serde_json::to_value(&plain).expect("serialize plain route");
    assert!(plain_json.get("body_contains").is_none());

    let matched =
        crate::Route::post_matching_ok("/api/v1/sessions/demo/filesystem", r#""kind":"diff""#, &1)
            .expect("matched route");
    let matched_json = serde_json::to_value(&matched).expect("serialize matched route");
    assert_eq!(
        matched_json.get("body_contains").and_then(|v| v.as_str()),
        Some(r#""kind":"diff""#)
    );
}

fn serialize_fs_request(path: &str, operation: gatehouse_wire::FilesystemOperation) -> String {
    use gatehouse_wire::{ActorId, EnsureValid, FilesystemRequest, RequestId, SessionId};

    let req = FilesystemRequest {
        request_id: "01960000-0000-7000-8000-000000000407"
            .parse::<RequestId>()
            .expect("request id"),
        actor_id: "01960000-0000-7000-8000-000000000001"
            .parse::<ActorId>()
            .expect("actor id"),
        session_id: SAMPLE_SESSION_ID.parse::<SessionId>().expect("session id"),
        root_id: "workspace".to_owned(),
        path: path.to_owned(),
        operation,
    };
    req.ensure_valid().expect("valid wire request");
    serde_json::to_string(&req).expect("serialize wire request")
}

fn match_fs_route(scenario_name: &str, body: &str) -> crate::Route {
    let fs_path = format!("/api/v1/sessions/{SAMPLE_SESSION_ID}/filesystem");
    let entry = scenario(scenario_name)
        .expect("scenario builds")
        .expect("scenario exists");
    entry
        .routes
        .into_iter()
        .find(|route| {
            route.method == "POST"
                && route.path == fs_path
                && route
                    .body_contains
                    .as_deref()
                    .is_none_or(|needle| body.contains(needle))
        })
        .expect("matching filesystem route")
}

#[test]
fn filesystem_default_routes_match_real_wire_requests() {
    use gatehouse_wire::{EnsureValid, FilesystemOperation, FilesystemRequest};

    let fs_path = format!("/api/v1/sessions/{SAMPLE_SESSION_ID}/filesystem");
    let default = scenario("default").expect("default").expect("exists");
    for route in default
        .routes
        .iter()
        .filter(|route| route.method == "POST" && route.path == fs_path)
    {
        let req: FilesystemRequest =
            serde_json::from_value(route.body["request"].clone()).expect("wire request");
        req.ensure_valid().expect("fixture request valid");
    }

    let cap = match_fs_route(
        "default",
        &serialize_fs_request("", FilesystemOperation::Capabilities),
    );
    assert_eq!(cap.body["outcome"]["response"]["kind"], "capabilities");
    assert_eq!(cap.body["outcome"]["response"]["is_write_supported"], true);

    let root_list = match_fs_route(
        "default",
        &serialize_fs_request(
            "",
            FilesystemOperation::List {
                after: None,
                limit: 256,
            },
        ),
    );
    assert_eq!(
        root_list.body["outcome"]["response"]["entries"][0]["name"],
        "crates"
    );

    let crates_list = match_fs_route(
        "default",
        &serialize_fs_request(
            "crates",
            FilesystemOperation::List {
                after: None,
                limit: 256,
            },
        ),
    );
    assert_eq!(
        crates_list.body["outcome"]["response"]["entries"][0]["name"],
        "apiclient"
    );

    let read_auth = match_fs_route(
        "default",
        &serialize_fs_request(
            "webui/app/src/auth.rs",
            FilesystemOperation::Read {
                offset: 0,
                length: 65_536,
            },
        ),
    );
    assert_eq!(read_auth.body["outcome"]["response"]["kind"], "read");
    assert_eq!(read_auth.body["request"]["path"], "webui/app/src/auth.rs");

    let changes = match_fs_route(
        "default",
        &serialize_fs_request("", FilesystemOperation::Changes),
    );
    assert_eq!(
        changes.body["outcome"]["response"]["files"]
            .as_array()
            .expect("files array")
            .len(),
        3
    );

    let diff_auth = match_fs_route(
        "default",
        &serialize_fs_request(
            "webui/app/src/auth.rs",
            FilesystemOperation::Diff { is_staged: false },
        ),
    );
    assert!(
        diff_auth.body["outcome"]["response"]["patch"]
            .as_str()
            .expect("patch string")
            .contains("webui/app/src/auth.rs")
    );

    let diff_client = match_fs_route(
        "default",
        &serialize_fs_request(
            "crates/apiclient/src/client.rs",
            FilesystemOperation::Diff { is_staged: true },
        ),
    );
    assert!(
        diff_client.body["outcome"]["response"]["patch"]
            .as_str()
            .expect("patch string")
            .contains("crates/apiclient/src/client.rs")
    );
}

#[test]
fn filesystem_variant_routes_cover_readonly_and_error_states() {
    use gatehouse_wire::FilesystemOperation;

    let ro_cap = match_fs_route(
        "files-readonly",
        &serialize_fs_request("", FilesystemOperation::Capabilities),
    );
    assert_eq!(
        ro_cap.body["outcome"]["response"]["is_write_supported"],
        false
    );

    let ro_changes = match_fs_route(
        "files-readonly",
        &serialize_fs_request("", FilesystemOperation::Changes),
    );
    assert_eq!(
        ro_changes.body["outcome"]["response"]["files"]
            .as_array()
            .expect("files array")
            .len(),
        0
    );

    let err_cap = match_fs_route(
        "files-error",
        &serialize_fs_request("", FilesystemOperation::Capabilities),
    );
    assert_eq!(err_cap.body["outcome"]["status"], "failed");
    assert_eq!(err_cap.body["outcome"]["reason"], "unavailable");
}

#[test]
fn coverage_scenarios_provide_expected_auth_member_and_edge_routes() {
    let reauth = scenario("reauth").expect("reauth builds").expect("exists");
    let sessions = reauth
        .routes
        .iter()
        .find(|r| r.path == "/api/v1/catalog/sessions")
        .expect("sessions route");
    assert_eq!(sessions.status, 401);

    let member = scenario("member").expect("member builds").expect("exists");
    let me = member
        .routes
        .iter()
        .find(|r| r.path == "/api/v1/browser/me")
        .expect("me route");
    assert_eq!(me.body["principal"]["is_admin"], false);

    let edge_write = match_fs_route(
        "files-edge",
        &serialize_fs_request(
            "webui/app/src/auth.rs",
            gatehouse_wire::FilesystemOperation::Write {
                bytes: b"test".to_vec(),
                expected_version: "v3".to_owned(),
            },
        ),
    );
    assert_eq!(edge_write.body["outcome"]["status"], "failed");
    assert_eq!(edge_write.body["outcome"]["reason"], "conflict");
}

#[test]
fn machines_fixture_includes_valid_libvirt_runtime_report() {
    use gatehouse_wire::{
        EnforcementScope, EnsureValid, ExecutionMechanism, HarnessIdentityMode, RuntimeBackend,
        RuntimeCapability,
    };

    let catalog = crate::data::machines_catalog(true);
    let libvirt = catalog
        .items
        .iter()
        .find(|doc| doc.value.runtime_backend == Some(RuntimeBackend::Libvirt))
        .expect("default machine fixtures include a libvirt orchestrator");
    let report = libvirt
        .value
        .runtime_report
        .as_ref()
        .expect("libvirt orchestrator includes a runtime report");
    report.ensure_valid().expect("libvirt runtime report valid");
    assert_eq!(report.mechanism, Some(ExecutionMechanism::LibvirtVm));
    assert_eq!(report.identity_mode, Some(HarnessIdentityMode::GuestUser));
    assert_eq!(
        report.enforcement_scope,
        Some(EnforcementScope::VirtualMachine)
    );
    assert!(
        libvirt
            .value
            .capabilities
            .contains(&RuntimeCapability::ResourceLimits)
    );
    assert!(libvirt.value.capabilities.contains(&RuntimeCapability::Pty));
    assert!(
        libvirt
            .value
            .capabilities
            .contains(&RuntimeCapability::NetworkIsolation)
    );
    assert!(libvirt.value.supports_staged_git_workspaces);
}

#[test]
fn machines_catalog_includes_valid_firecracker_runtime_report() {
    use gatehouse_wire::{EnsureValid, ExecutionMechanism, RuntimeBackend, RuntimeCapability};

    let catalog = crate::data::machines_catalog(true);
    let firecracker = catalog
        .items
        .iter()
        .find(|doc| doc.value.runtime_backend == Some(RuntimeBackend::Firecracker))
        .expect("firecracker machine fixture");
    let report = firecracker
        .value
        .runtime_report
        .as_ref()
        .expect("firecracker runtime report");
    report.ensure_valid().expect("valid runtime report");
    assert_eq!(report.mechanism, Some(ExecutionMechanism::FirecrackerVm));
    assert!(
        firecracker
            .value
            .capabilities
            .contains(&RuntimeCapability::ResourceLimits)
    );
    assert!(
        firecracker
            .value
            .capabilities
            .contains(&RuntimeCapability::Pty)
    );
    assert!(
        firecracker
            .value
            .capabilities
            .contains(&RuntimeCapability::NetworkIsolation)
    );
    assert!(firecracker.value.supports_staged_git_workspaces);
}

#[test]
fn machines_catalog_includes_valid_bwrap_runtime_report() {
    use gatehouse_wire::{EnsureValid, ExecutionMechanism, RuntimeBackend, RuntimeCapability};

    let catalog = crate::data::machines_catalog(true);
    let bwrap = catalog
        .items
        .iter()
        .find(|doc| doc.value.runtime_backend == Some(RuntimeBackend::Bwrap))
        .expect("bwrap machine fixture");
    assert_eq!(bwrap.value.id, "worker-bwrap");
    assert_eq!(bwrap.value.capacity, 6);
    let report = bwrap
        .value
        .runtime_report
        .as_ref()
        .expect("bwrap runtime report");
    report.ensure_valid().expect("valid runtime report");
    assert_eq!(report.mechanism, Some(ExecutionMechanism::BwrapSandbox));
    for cap in [
        RuntimeCapability::ProcessExecution,
        RuntimeCapability::IndependentTermination,
        RuntimeCapability::FilesystemIsolation,
        RuntimeCapability::SecretIsolation,
        RuntimeCapability::ResourceLimits,
        RuntimeCapability::HttpPolicy,
        RuntimeCapability::DnsPolicy,
        RuntimeCapability::GitSshProxy,
        RuntimeCapability::Pty,
        RuntimeCapability::NetworkIsolation,
    ] {
        assert!(bwrap.value.capabilities.contains(&cap), "missing {cap:?}");
    }
    assert!(bwrap.value.supports_staged_git_workspaces);
}

#[test]
fn unknown_scenario_returns_none() {
    assert!(scenario("nonexistent").expect("lookup ok").is_none());
}

#[test]
fn default_machines_catalog_includes_accurate_kubernetes_report() {
    use gatehouse_wire::{ExecutionMechanism, RuntimeBackend, RuntimeCapability};

    let catalog = crate::data::machines_catalog(true);
    let k3s = catalog
        .items
        .iter()
        .find(|row| row.value.runtime_backend == Some(RuntimeBackend::Kubernetes))
        .expect("kubernetes fixture orchestrator");
    let report = k3s
        .value
        .runtime_report
        .as_ref()
        .expect("kubernetes runtime report");
    assert_eq!(report.mechanism, Some(ExecutionMechanism::KubernetesPod));
    assert_eq!(report.limitations.len(), 2);
    assert!(k3s.value.supports_staged_git_workspaces);
    assert_eq!(
        k3s.value.capabilities,
        BTreeSet::from([
            RuntimeCapability::ProcessExecution,
            RuntimeCapability::IndependentTermination,
            RuntimeCapability::Pty,
            RuntimeCapability::ResourceLimits,
            RuntimeCapability::HttpPolicy,
            RuntimeCapability::DnsPolicy,
            RuntimeCapability::NetworkIsolation,
        ])
    );
}

#[test]
fn worker_templates_cover_all_provisioners_and_setup_attention_clears_them() {
    use gatehouse_wire::{RuntimeBackend, RuntimePlacement};
    use wire_workers::WorkerBackend;

    let templates = crate::data::worker_templates(true);
    let expected = [
        (
            "k8s-pod-runner",
            WorkerBackend::Kubernetes,
            None,
            RuntimeBackend::Kubernetes,
            RuntimePlacement::KubernetesPod,
        ),
        (
            "kvm-docker",
            WorkerBackend::Libvirt,
            None,
            RuntimeBackend::Docker,
            RuntimePlacement::VirtualMachine,
        ),
        (
            "fc-local",
            WorkerBackend::Firecracker,
            None,
            RuntimeBackend::Local,
            RuntimePlacement::VirtualMachine,
        ),
        (
            "linux-small",
            WorkerBackend::Firemage,
            None,
            RuntimeBackend::Firemage,
            RuntimePlacement::VirtualMachine,
        ),
        (
            "docker-local",
            WorkerBackend::Docker,
            None,
            RuntimeBackend::Local,
            RuntimePlacement::SharedContainer,
        ),
        (
            "podman-local",
            WorkerBackend::Podman,
            None,
            RuntimeBackend::Local,
            RuntimePlacement::SharedContainer,
        ),
        (
            "ssh-linux-host",
            WorkerBackend::Ssh,
            None,
            RuntimeBackend::Local,
            RuntimePlacement::Host,
        ),
        (
            "proxmox-vm",
            WorkerBackend::External,
            Some("proxmox"),
            RuntimeBackend::Docker,
            RuntimePlacement::VirtualMachine,
        ),
        (
            "aws-ec2-docker",
            WorkerBackend::AwsEc2,
            None,
            RuntimeBackend::Docker,
            RuntimePlacement::VirtualMachine,
        ),
        (
            "boat-microvm",
            WorkerBackend::Boat,
            None,
            RuntimeBackend::Local,
            RuntimePlacement::VirtualMachine,
        ),
    ];
    assert_eq!(templates.len(), expected.len());
    for (id, backend, provider, runtime, placement) in expected {
        assert!(
            templates.iter().any(|t| {
                t.id == id
                    && t.backend == backend
                    && t.display_provider.as_deref() == provider
                    && t.runtime_backend == Some(runtime)
                    && t.placement == Some(placement)
            }),
            "missing expected template {id}"
        );
    }
}

#[test]
fn setup_attention_clears_worker_templates_and_exposes_voice_defaults() {
    use wire_workers::WorkerLeaseState;

    let leases = crate::data::worker_leases(true);
    assert_eq!(leases.items.len(), 2);
    assert!(
        leases
            .items
            .iter()
            .any(|l| l.template_id == "linux-small" && l.state == WorkerLeaseState::Ready)
    );
    assert!(
        leases
            .items
            .iter()
            .any(|l| l.template_id == "k8s-pod-runner" && l.state == WorkerLeaseState::Enrolling)
    );

    let attention = scenario("setup-attention")
        .expect("setup-attention builds")
        .expect("setup-attention exists");
    let tpl_route = attention
        .routes
        .iter()
        .find(|r| r.path == "/api/v1/worker-templates")
        .expect("setup-attention defines /api/v1/worker-templates");
    assert_eq!(tpl_route.body, serde_json::json!([]));

    let default = scenario("default").expect("default").expect("exists");
    let default_voice = default
        .routes
        .iter()
        .find(|r| r.path == "/api/v1/browser/voice")
        .expect("default defines /api/v1/browser/voice");
    assert_eq!(
        default_voice.body,
        serde_json::json!({
            "server_transcription": false,
            "server_tts": false,
            "tts_voices": [],
            "default_tts_voice": null,
            "conversation_mode": true,
        })
    );

    let attention_voice = attention
        .routes
        .iter()
        .find(|r| r.path == "/api/v1/browser/voice")
        .expect("setup-attention defines /api/v1/browser/voice");
    assert_eq!(
        attention_voice.body,
        serde_json::json!({
            "server_transcription": true,
            "server_tts": true,
            "tts_voices": ["af_heart", "af_bella", "am_adam"],
            "default_tts_voice": "af_heart",
            "conversation_mode": true,
        })
    );
}

#[test]
fn skills_catalog_and_asset_credentials_cover_remote_asset_states() {
    use gatehouse_wire::{
        AssetFetchStatus, AssetKind, AssetRefreshPolicy, CredentialPurpose, SkillSource,
    };

    let catalog = crate::data::skills_catalog(true);
    assert_eq!(catalog.items.len(), 4);

    let inline = catalog
        .items
        .iter()
        .find(|row| row.id == "rust-review")
        .expect("inline skill");
    assert!(!inline.value.definition.source.is_remote());

    let manual = catalog
        .items
        .iter()
        .find(|row| row.id == "org-coding-standards")
        .expect("manual remote instruction");
    assert_eq!(manual.value.definition.kind, AssetKind::Instruction);
    assert_eq!(
        manual.value.definition.refresh_policy,
        AssetRefreshPolicy::Manual
    );
    assert!(manual.value.definition.expected_sha256.is_some());
    assert_eq!(manual.value.last_fetch_status, AssetFetchStatus::Ok);

    let on_attach = catalog
        .items
        .iter()
        .find(|row| row.id == "security-audit-skill")
        .expect("on-attach git skill");
    assert!(matches!(
        on_attach.value.definition.source,
        SkillSource::Git { .. }
    ));
    assert_eq!(
        on_attach.value.definition.refresh_policy,
        AssetRefreshPolicy::OnAttach
    );
    assert_eq!(
        on_attach.value.definition.credential_id.as_deref(),
        Some(crate::data::SAMPLE_ASSET_SECRET_ID)
    );
    assert_eq!(on_attach.value.file_digests.len(), 2);

    let broken = catalog
        .items
        .iter()
        .find(|row| row.id == "broken-remote-cmd")
        .expect("failed remote command");
    assert_eq!(broken.value.definition.kind, AssetKind::Command);
    assert!(matches!(
        broken.value.last_fetch_status,
        AssetFetchStatus::Failed { ref code, .. } if code == "timeout"
    ));

    let creds = crate::data::credentials(true);
    let asset_cred = creds
        .iter()
        .find(|c| c.metadata.id == crate::data::SAMPLE_ASSET_SECRET_ID)
        .expect("AssetFetch credential fixture");
    assert!(asset_cred.metadata.git.is_none());
    assert!(asset_cred.metadata.ai.is_none());
    assert_eq!(
        asset_cred.metadata.allowed_environment_names,
        ["ASSET_AUTH"]
    );
    assert!(asset_cred.metadata.allowed_deliveries.iter().any(|d| {
        d.purpose == CredentialPurpose::AssetFetch && d.recipient == "security-audit-skill"
    }));

    let default = scenario("default").expect("default").expect("exists");
    let has_route = |method: &str, path: &str| {
        default
            .routes
            .iter()
            .any(|r| r.method == method && r.path == path)
    };
    assert!(has_route(
        "GET",
        &format!(
            "/api/v1/credentials/{}/grants",
            crate::data::SAMPLE_ASSET_SECRET_ID
        )
    ));
    assert!(has_route(
        "POST",
        "/api/v1/skills/org-coding-standards/refetch"
    ));
    assert!(has_route(
        "POST",
        "/api/v1/skills/security-audit-skill/refetch"
    ));
    assert!(has_route(
        "POST",
        "/api/v1/skills/broken-remote-cmd/refetch"
    ));
}

#[test]
fn network_restriction_fixtures_cover_all_three_modes_prompts_and_capabilities() {
    use gatehouse_wire::{
        EnsureValid, HarnessEvent, NetworkPolicyMode, NetworkPromptOutcome, RuntimeCapability,
        ServiceProtocol,
    };

    let policies = crate::data::network_policies(true);
    let modes: BTreeSet<_> = policies.iter().map(|row| row.value.mode as u8).collect();
    assert_eq!(modes.len(), 3);
    assert!(
        policies
            .iter()
            .any(|row| row.value.mode == NetworkPolicyMode::DefaultDeny)
    );
    assert!(
        policies
            .iter()
            .any(|row| row.value.mode == NetworkPolicyMode::DefaultAllow)
    );
    assert!(
        policies
            .iter()
            .any(|row| row.value.mode == NetworkPolicyMode::Prompt)
    );
    for row in &policies {
        row.value
            .resolve(row.revision)
            .ensure_valid()
            .expect("network policy fixture must be wire-valid");
    }

    let approval_events = crate::data::approval_session_events();
    assert!(approval_events.iter().any(|env| matches!(
        &env.event,
        HarnessEvent::NetworkPromptRequested {
            host,
            port: 443,
            protocol: ServiceProtocol::Https,
            policy_label: Some(label),
            ..
        } if host == "registry.npmjs.org" && label == "Prompted egress"
    )));

    let rich_events = crate::data::session_rich_events();
    let requested = rich_events.iter().find_map(|env| match &env.event {
        HarnessEvent::NetworkPromptRequested {
            request_id,
            turn_id,
            ..
        } => Some((*request_id, *turn_id)),
        _ => None,
    });
    let resolved = rich_events.iter().find_map(|env| match &env.event {
        HarnessEvent::NetworkPromptResolved {
            request_id,
            turn_id,
            decision: NetworkPromptOutcome::AllowSession,
            ..
        } => Some((*request_id, *turn_id)),
        _ => None,
    });
    assert!(requested.is_some());
    assert_eq!(requested, resolved);

    let machines = crate::data::machines_catalog(true);
    let policy_machine = machines
        .items
        .iter()
        .find(|row| row.id == "worker-alpha")
        .expect("worker-alpha fixture");
    assert!(
        policy_machine
            .value
            .capabilities
            .contains(&RuntimeCapability::HttpPolicy)
    );
    assert!(
        policy_machine
            .value
            .capabilities
            .contains(&RuntimeCapability::DnsPolicy)
    );
    assert!(
        !policy_machine
            .value
            .capabilities
            .contains(&RuntimeCapability::ServiceTunnels)
    );
    assert!(
        policy_machine
            .value
            .capabilities
            .contains(&RuntimeCapability::NetworkIsolation)
    );
    assert!(policy_machine.value.supports_staged_git_workspaces);
}

#[test]
fn terminal_unsupported_scenario_exposes_501_and_missing_isolation() {
    let entry = scenario("terminal-unsupported")
        .expect("terminal-unsupported builds")
        .expect("terminal-unsupported exists");
    assert!(entry.routes.iter().any(|r| r.method == "POST"
        && r.path == format!("/api/v1/sessions/{SAMPLE_SESSION_ID}/terminals")
        && r.status == 501));
    let machines = entry
        .routes
        .iter()
        .find(|r| r.path == "/api/v1/catalog/machines")
        .expect("machines route");
    let items = machines.body["items"].as_array().expect("items array");
    assert_eq!(items.len(), 2);
    for item in items {
        let caps = item["value"]["capabilities"]
            .as_array()
            .expect("capabilities array");
        assert!(!caps.iter().any(|c| c == "pty" || c == "network_isolation"));
    }
}

#[test]
fn agent_tools_fixtures_pass_ensure_valid_and_wire_all_routes() {
    use gatehouse_wire::EnsureValid;

    let view = crate::data::session_agent_tools_view(true);
    view.profile_policy
        .ensure_valid()
        .expect("profile policy valid");
    view.effective_policy
        .ensure_valid()
        .expect("effective policy valid");
    view.lineage.ensure_valid().expect("lineage valid");
    if let Some(override_patch) = &view.session_override {
        override_patch
            .ensure_valid()
            .expect("session override valid");
        assert!(override_patch.is_narrowing(&view.profile_policy));
    }

    for grant in crate::data::session_agent_tool_grants(true) {
        grant.ensure_valid().expect("grant valid");
    }
    let audit = crate::data::session_agent_tool_audit(true);
    assert_eq!(audit.items.len(), 3);
    for row in &audit.items {
        row.ensure_valid().expect("audit record valid");
    }
    let children = crate::data::session_agent_tool_children(true);
    assert_eq!(children.len(), 2);
    assert!(
        children
            .iter()
            .any(|c| c.template_id.as_deref() == Some("k8s-pod-runner"))
    );

    let dedicated = scenario("agent-tools")
        .expect("agent-tools builds")
        .expect("agent-tools exists");
    let catalog = dedicated
        .routes
        .iter()
        .find(|r| r.path == "/api/v1/catalog/sessions")
        .expect("sessions catalog route");
    let items = catalog.body["items"].as_array().expect("items array");
    assert!(items.iter().any(|row| {
        row["value"]["spawned_by_agent"] == true
            && row["value"]["spawn_depth"] == 1
            && row["value"]["parent_session_id"] == SAMPLE_SESSION_ID
    }));

    for suffix in [
        "/agent-tools",
        "/agent-tools/grants",
        "/agent-tools/children",
        "/agent-tools/audit",
    ] {
        let path = format!("/api/v1/sessions/{SAMPLE_SESSION_ID}{suffix}");
        assert!(
            dedicated
                .routes
                .iter()
                .any(|r| r.method == "GET" && r.path == path),
            "missing GET {path}"
        );
    }
    assert!(
        dedicated
            .routes
            .iter()
            .any(|r| r.method == "GET" && r.path == "/api/v1/agent-tools/grants")
    );

    let err = scenario("error").expect("error builds").expect("exists");
    assert!(
        err.routes
            .iter()
            .any(|r| r.path == "/api/v1/agent-tools/grants" && r.status == 503)
    );
}

#[test]
fn session_multimedia_scenario_validates_attachments_and_events() {
    use gatehouse_wire::EnsureValid;

    for att in crate::data::session_multimedia_attachments() {
        att.ensure_valid().expect("valid session attachment");
    }
    for msg in crate::data::session_multimedia_messages().items {
        assert_eq!(msg.attachments.len(), 3);
        for att in msg.attachments {
            att.ensure_valid().expect("valid message attachment");
        }
    }
    for event in crate::data::session_multimedia_events() {
        event.ensure_valid().expect("valid multimedia event");
    }

    let entry = scenario("session-multimedia")
        .expect("session-multimedia builds")
        .expect("session-multimedia exists");
    assert!(
        entry
            .routes
            .iter()
            .any(|r| r.path == format!("/api/v1/sessions/{SAMPLE_SESSION_ID}/attachments"))
    );
}

#[test]
fn authenticated_scenarios_populate_sse_routes_and_virtualized_transcript_data() {
    use crate::data::SAMPLE_SECOND_SESSION_ID;

    let default = scenario("default")
        .expect("default builds")
        .expect("default exists");
    let sse_paths: BTreeSet<&str> = default.sse.iter().map(|r| r.path.as_str()).collect();
    assert!(sse_paths.contains("/api/v1/sessions/stream"));
    assert!(sse_paths.contains(format!("/api/v1/sessions/{SAMPLE_SESSION_ID}/stream").as_str()));
    assert!(
        sse_paths.contains(format!("/api/v1/sessions/{SAMPLE_SECOND_SESSION_ID}/stream").as_str())
    );
    assert!(
        sse_paths
            .contains(format!("/api/v1/sessions/{SAMPLE_SESSION_ID}/terminals/*/stream").as_str())
    );
    let term_sse = default
        .sse
        .iter()
        .find(|r| r.path == format!("/api/v1/sessions/{SAMPLE_SESSION_ID}/terminals/*/stream"))
        .expect("terminal sse stub");
    assert!(
        term_sse
            .events
            .iter()
            .any(|ev| ev.event.as_deref() == Some("terminal_output"))
    );
    assert!(
        term_sse
            .events
            .iter()
            .any(|ev| ev.event.as_deref() == Some("terminal_state"))
    );

    let empty = scenario("empty")
        .expect("empty builds")
        .expect("empty exists");
    assert!(
        empty
            .sse
            .iter()
            .any(|r| r.path == "/api/v1/sessions/stream")
    );

    for name in scenario_names() {
        let entry = scenario(name)
            .expect("scenario builds")
            .expect("scenario exists");
        for route in &entry.sse {
            assert!(
                route.path.starts_with("/api/v1/"),
                "sse route '{}' in scenario '{name}' must start with /api/v1/",
                route.path
            );
        }
    }

    let virt = scenario("session-virtualized")
        .expect("session-virtualized builds")
        .expect("session-virtualized exists");
    let messages_route = virt
        .routes
        .iter()
        .find(|r| r.path == format!("/api/v1/sessions/{SAMPLE_SESSION_ID}/messages"))
        .expect("messages route");
    let items = messages_route.body["items"]
        .as_array()
        .expect("items array");
    assert_eq!(items.len(), 36);
    let events_route = virt
        .routes
        .iter()
        .find(|r| r.path == format!("/api/v1/sessions/{SAMPLE_SESSION_ID}/events"))
        .expect("events route");
    let events = events_route.body.as_array().expect("events array");
    assert!(events.len() < 100);
    assert!(events.len() > 70);
}

#[test]
fn web_push_routes_are_present_across_default_empty_and_error_scenarios() {
    let default = scenario("default")
        .expect("default builds")
        .expect("exists");
    for (method, path) in [
        ("GET", "/api/v1/browser/push/config"),
        ("GET", "/api/v1/browser/push/subscriptions"),
        ("POST", "/api/v1/browser/push/subscriptions"),
        ("DELETE", "/api/v1/browser/push/subscriptions/*"),
        ("POST", "/api/v1/browser/push/test"),
    ] {
        assert!(
            default
                .routes
                .iter()
                .any(|r| r.method == method && r.path == path),
            "missing {method} {path} in default scenario"
        );
    }

    let empty = scenario("empty").expect("empty builds").expect("exists");
    assert!(
        empty
            .routes
            .iter()
            .any(|r| r.method == "GET" && r.path == "/api/v1/browser/push/config")
    );
    let empty_subs = empty
        .routes
        .iter()
        .find(|r| r.method == "GET" && r.path == "/api/v1/browser/push/subscriptions")
        .expect("empty push subscriptions route");
    assert_eq!(empty_subs.body["subscriptions"], serde_json::json!([]));

    for (name, expected_status) in [("signed-out", 401), ("error", 503)] {
        let entry = scenario(name).expect("builds").expect("exists");
        for path in [
            "/api/v1/browser/push/config",
            "/api/v1/browser/push/subscriptions",
        ] {
            assert!(
                entry
                    .routes
                    .iter()
                    .any(|r| r.method == "GET" && r.path == path && r.status == expected_status),
                "missing {expected_status} GET {path} in {name}"
            );
        }
    }
}

#[test]
fn preview_fixtures_pass_ensure_valid_and_wire_all_scenarios() {
    use gatehouse_wire::{EnsureValid, PreviewTunnel, PreviewTunnelList};

    let active = crate::data::preview_list_active();
    active.ensure_valid().expect("active preview list valid");
    assert!(active.available);
    assert_eq!(active.items.len(), 2);

    let empty = crate::data::preview_list_empty();
    empty.ensure_valid().expect("empty preview list valid");
    assert!(empty.available);
    assert_eq!(empty.items, Vec::new());

    let unavailable = crate::data::preview_list_unavailable();
    unavailable
        .ensure_valid()
        .expect("unavailable preview list valid");
    assert!(!unavailable.available);
    assert!(unavailable.unavailable_reason.is_some());

    let created = crate::data::preview_create_response();
    created.ensure_valid().expect("created preview valid");
    assert_eq!(created.url, "about:blank");

    let preview_path = format!("/api/v1/sessions/{SAMPLE_SESSION_ID}/preview");
    let delete_path = format!(
        "/api/v1/sessions/{SAMPLE_SESSION_ID}/preview/{}",
        crate::data::SAMPLE_PREVIEW_ID
    );
    let second_preview_path = format!(
        "/api/v1/sessions/{}/preview",
        crate::data::SAMPLE_SECOND_SESSION_ID
    );

    let default = scenario("default").expect("default").expect("exists");
    let default_get = default
        .routes
        .iter()
        .find(|r| r.method == "GET" && r.path == preview_path)
        .expect("default GET preview route");
    let parsed_list: PreviewTunnelList =
        serde_json::from_value(default_get.body.clone()).expect("decode preview list");
    parsed_list.ensure_valid().expect("decoded list valid");
    assert!(parsed_list.available);

    let default_post = default
        .routes
        .iter()
        .find(|r| r.method == "POST" && r.path == preview_path)
        .expect("default POST preview route");
    let parsed_tunnel: PreviewTunnel =
        serde_json::from_value(default_post.body.clone()).expect("decode preview tunnel");
    parsed_tunnel.ensure_valid().expect("decoded tunnel valid");

    assert!(
        default
            .routes
            .iter()
            .any(|r| r.method == "DELETE" && r.path == delete_path)
    );
    let second_get = default
        .routes
        .iter()
        .find(|r| r.method == "GET" && r.path == second_preview_path)
        .expect("second session GET preview route");
    assert_eq!(second_get.body["available"], false);

    let rich = scenario("session-rich")
        .expect("session-rich")
        .expect("exists");
    let rich_get = rich
        .routes
        .iter()
        .find(|r| r.method == "GET" && r.path == preview_path)
        .expect("session-rich GET preview route");
    assert_eq!(rich_get.body["available"], false);

    let err = scenario("error").expect("error").expect("exists");
    assert!(
        err.routes
            .iter()
            .any(|r| r.method == "GET" && r.path == preview_path && r.status == 503)
    );
    let signed_out = scenario("signed-out").expect("signed-out").expect("exists");
    assert!(
        signed_out
            .routes
            .iter()
            .any(|r| r.method == "GET" && r.path == preview_path && r.status == 401)
    );
}

#[test]
fn external_mcp_and_acp_fixtures_are_wire_valid_and_routed() {
    use gatehouse_wire::{EnsureValid, HarnessKind};

    let servers = crate::data::mcp_servers(true);
    assert_eq!(servers.len(), 3);
    for row in &servers {
        row.value
            .ensure_valid()
            .expect("external MCP server fixture must be wire-valid");
    }
    assert!(servers[0].value.approved && servers[0].value.transport.is_stdio());
    assert!(servers[1].value.approved && servers[1].value.transport.is_network());
    assert!(!servers[2].value.approved && servers[2].value.transport.is_network());

    let machines = crate::data::machines_catalog(true);
    let alpha = machines
        .items
        .iter()
        .find(|row| row.id == "worker-alpha")
        .expect("worker-alpha");
    assert_eq!(alpha.value.acp_agents.len(), 2);
    for agent in &alpha.value.acp_agents {
        agent.ensure_valid().expect("valid ACP agent descriptor");
    }

    let profiles = crate::data::profiles_catalog(true);
    let profile = &profiles.items[0].value;
    assert!(profile.harnesses.contains(&HarnessKind::Acp));
    assert!(profile.allowed_mcp_server_ids.contains("git-mcp"));
    assert!(profile.allowed_mcp_server_ids.contains("linear-mcp"));
    assert!(profile.acp_agent_ids.contains("cursor"));
    assert!(profile.acp_agent_ids.contains("kiro"));

    let default = scenario("default")
        .expect("default builds")
        .expect("exists");
    for (method, path) in [
        ("GET", "/api/v1/mcp-servers"),
        ("GET", "/api/v1/mcp-servers/linear-mcp"),
        ("PUT", "/api/v1/mcp-servers/linear-mcp"),
        ("DELETE", "/api/v1/mcp-servers/linear-mcp"),
        ("POST", "/api/v1/mcp-servers/linear-mcp/approve"),
    ] {
        assert!(
            default
                .routes
                .iter()
                .any(|r| r.method == method && r.path == path),
            "missing route {method} {path}"
        );
    }
}

#[test]
fn git_connections_notification_destinations_and_workflow_webhook_fixtures_are_wired() {
    let default_sc = scenario("default")
        .expect("default builds")
        .expect("default exists");
    let webhook_path = format!("/api/v1/workflows/{SAMPLE_WORKFLOW_ID}/webhook");
    let deliveries_path = format!("/api/v1/workflows/{SAMPLE_WORKFLOW_ID}/webhook/deliveries");
    for path in [
        "/api/v1/git-connections".to_owned(),
        "/api/v1/notification-destinations".to_owned(),
        webhook_path.clone(),
        deliveries_path.clone(),
    ] {
        assert!(
            default_sc
                .routes
                .iter()
                .any(|r| r.method == "GET" && r.path == path && r.status == 200),
            "missing GET {path} in default scenario"
        );
    }
    let wf_route = default_sc
        .routes
        .iter()
        .find(|r| r.method == "GET" && r.path == "/api/v1/workflows")
        .expect("workflows route");
    let page: wire_workflows::WorkflowPage<wire_workflows::Workflow> =
        serde_json::from_value(wf_route.body.clone()).expect("deserialize workflows");
    assert_eq!(page.items.len(), 1);
    assert!(page.items[0].has_webhook);
    assert!(
        page.items[0]
            .definition
            .schedule
            .as_ref()
            .is_some_and(wire_workflows::Schedule::is_cron)
    );

    let err_sc = scenario("error")
        .expect("error builds")
        .expect("error exists");
    for path in [
        "/api/v1/git-connections",
        "/api/v1/notification-destinations",
    ] {
        assert!(
            err_sc
                .routes
                .iter()
                .any(|r| r.method == "GET" && r.path == path && r.status == 503),
            "missing 503 error route for {path}"
        );
    }
}
