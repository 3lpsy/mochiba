use gatehouse_webui_api::{WorkerBackend, WorkerTemplate};
use gatehouse_wire::{ProfileId, RuntimeBackend, RuntimePlacement};

use crate::fork::format_template_choice;

#[test]
fn fork_template_choice_formats_ssh_with_and_without_runtime_backend() {
    let typed = WorkerTemplate {
        id: "ssh-linux-host".into(),
        profile_id: ProfileId::new(),
        backend: WorkerBackend::Ssh,
        display_provider: None,
        capacity: 2,
        lifetime_seconds: 3_600,
        runtime_backend: Some(RuntimeBackend::Local),
        placement: Some(RuntimePlacement::Host),
        description: None,
    };
    assert_eq!(
        format_template_choice(&typed),
        "ssh-linux-host · SSH (Local runtime) · on demand"
    );

    let untyped = WorkerTemplate {
        runtime_backend: None,
        placement: None,
        ..typed
    };
    assert_eq!(
        format_template_choice(&untyped),
        "ssh-linux-host · SSH · on demand"
    );
}

#[test]
fn fork_template_choice_formats_external_with_and_without_display_provider() {
    let named = WorkerTemplate {
        id: "proxmox-vm".into(),
        profile_id: ProfileId::new(),
        backend: WorkerBackend::External,
        display_provider: Some("proxmox".into()),
        capacity: 4,
        lifetime_seconds: 3_600,
        runtime_backend: Some(RuntimeBackend::Docker),
        placement: Some(RuntimePlacement::VirtualMachine),
        description: None,
    };
    assert_eq!(
        format_template_choice(&named),
        "proxmox-vm · External (proxmox) (Docker runtime) · on demand"
    );

    let unnamed = WorkerTemplate {
        display_provider: None,
        runtime_backend: None,
        ..named
    };
    assert_eq!(
        format_template_choice(&unnamed),
        "proxmox-vm · External · on demand"
    );
}
