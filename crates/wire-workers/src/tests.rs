use gatehouse_wire::{ProfileId, RuntimeBackend, RuntimePlacement};
use serde_json::json;

use crate::{WorkerBackend, WorkerTemplate};

#[test]
fn worker_template_deserializes_legacy_payload_without_optional_fields() {
    let profile_id = ProfileId::new();
    let payload = json!({
        "id": "linux-small",
        "profile_id": profile_id,
        "backend": "kubernetes",
        "capacity": 2,
        "lifetime_seconds": 3600
    });
    let template: WorkerTemplate = serde_json::from_value(payload).unwrap();
    assert_eq!(template.backend, WorkerBackend::Kubernetes);
    assert_eq!(template.display_provider, None);
    assert_eq!(template.runtime_backend, None);
    assert_eq!(template.placement, None);
    assert_eq!(template.description, None);

    let serialized = serde_json::to_value(&template).unwrap();
    let object = serialized.as_object().unwrap();
    assert!(!object.contains_key("display_provider"));
    assert!(!object.contains_key("runtime_backend"));
    assert!(!object.contains_key("placement"));
    assert!(!object.contains_key("description"));
}

#[test]
fn worker_template_round_trips_firecracker_and_optional_metadata() {
    let template = WorkerTemplate {
        id: "fc-sandbox".to_owned(),
        profile_id: ProfileId::new(),
        backend: WorkerBackend::Firecracker,
        display_provider: None,
        capacity: 4,
        lifetime_seconds: 1800,
        runtime_backend: Some(RuntimeBackend::Local),
        placement: Some(RuntimePlacement::VirtualMachine),
        description: Some("Isolated microVM worker".to_owned()),
    };
    let encoded = serde_json::to_value(&template).unwrap();
    assert_eq!(encoded["backend"], "firecracker");
    assert!(encoded.get("display_provider").is_none());
    assert_eq!(encoded["runtime_backend"], "local");
    assert_eq!(encoded["placement"], "virtual_machine");
    assert_eq!(encoded["description"], "Isolated microVM worker");

    let decoded: WorkerTemplate = serde_json::from_value(encoded).unwrap();
    assert_eq!(decoded, template);
}

#[test]
fn worker_template_round_trips_docker_and_podman_backends() {
    for (backend, expected) in [
        (WorkerBackend::Docker, "docker"),
        (WorkerBackend::Podman, "podman"),
    ] {
        let template = WorkerTemplate {
            id: format!("{expected}-local"),
            profile_id: ProfileId::new(),
            backend,
            display_provider: None,
            capacity: 2,
            lifetime_seconds: 3600,
            runtime_backend: Some(RuntimeBackend::Local),
            placement: Some(RuntimePlacement::SharedContainer),
            description: Some(format!("Single-host {expected} orchestrator")),
        };
        let encoded = serde_json::to_value(&template).unwrap();
        assert_eq!(encoded["backend"], expected);
        assert_eq!(encoded["placement"], "shared_container");
        let decoded: WorkerTemplate = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, template);
    }
}

#[test]
fn worker_template_round_trips_ssh_backend_with_host_placement() {
    let template = WorkerTemplate {
        id: "ssh-linux-host".to_owned(),
        profile_id: ProfileId::new(),
        backend: WorkerBackend::Ssh,
        display_provider: None,
        capacity: 2,
        lifetime_seconds: 3_600,
        runtime_backend: Some(RuntimeBackend::Local),
        placement: Some(RuntimePlacement::Host),
        description: Some("Ephemeral SSH host orchestrator".to_owned()),
    };
    let encoded = serde_json::to_value(&template).unwrap();
    assert_eq!(encoded["backend"], "ssh");
    assert_eq!(encoded["runtime_backend"], "local");
    assert_eq!(encoded["placement"], "host");
    assert_eq!(encoded["description"], "Ephemeral SSH host orchestrator");

    let decoded: WorkerTemplate = serde_json::from_value(encoded).unwrap();
    assert_eq!(decoded, template);
}

#[test]
fn worker_template_round_trips_external_backend_and_display_provider() {
    let template = WorkerTemplate {
        id: "proxmox-vm".to_owned(),
        profile_id: ProfileId::new(),
        backend: WorkerBackend::External,
        display_provider: Some("proxmox".to_owned()),
        capacity: 4,
        lifetime_seconds: 3600,
        runtime_backend: Some(RuntimeBackend::Docker),
        placement: Some(RuntimePlacement::VirtualMachine),
        description: Some("Proxmox VE bridge".to_owned()),
    };
    let encoded = serde_json::to_value(&template).unwrap();
    assert_eq!(encoded["backend"], "external");
    assert_eq!(encoded["display_provider"], "proxmox");

    let decoded: WorkerTemplate = serde_json::from_value(encoded).unwrap();
    assert_eq!(decoded, template);

    let without_provider = WorkerTemplate {
        display_provider: None,
        ..template
    };
    let encoded_none = serde_json::to_value(&without_provider).unwrap();
    assert_eq!(encoded_none["backend"], "external");
    assert!(encoded_none.get("display_provider").is_none());
    let decoded_none: WorkerTemplate = serde_json::from_value(encoded_none).unwrap();
    assert_eq!(decoded_none.display_provider, None);
}

#[test]
fn worker_backend_round_trips_aws_ec2_and_as_str_matches_wire_names() {
    let cases = [
        (WorkerBackend::Kubernetes, "kubernetes"),
        (WorkerBackend::Libvirt, "libvirt"),
        (WorkerBackend::Firemage, "firemage"),
        (WorkerBackend::Firecracker, "firecracker"),
        (WorkerBackend::Docker, "docker"),
        (WorkerBackend::Podman, "podman"),
        (WorkerBackend::Ssh, "ssh"),
        (WorkerBackend::External, "external"),
        (WorkerBackend::AwsEc2, "aws_ec2"),
        (WorkerBackend::Boat, "boat"),
    ];
    for (variant, expected) in cases {
        assert_eq!(variant.as_str(), expected);
        let encoded = serde_json::to_value(variant).unwrap();
        assert_eq!(encoded, expected);
        let decoded: WorkerBackend = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, variant);
    }
}

#[test]
fn worker_template_round_trips_boat_backend() {
    let template = WorkerTemplate {
        id: "boat-microvm".to_owned(),
        profile_id: ProfileId::new(),
        backend: WorkerBackend::Boat,
        display_provider: None,
        capacity: 4,
        lifetime_seconds: 3_600,
        runtime_backend: Some(RuntimeBackend::Local),
        placement: Some(RuntimePlacement::VirtualMachine),
        description: Some(
            "Cloud boat.dev microVM executing zero-secret local sessions.".to_owned(),
        ),
    };
    let encoded = serde_json::to_value(&template).unwrap();
    assert_eq!(encoded["backend"], "boat");
    let decoded: WorkerTemplate = serde_json::from_value(encoded).unwrap();
    assert_eq!(decoded, template);
}
