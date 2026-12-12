use gatehouse_wire::{ExecutionTarget, NetworkAccess, SessionIdentity};

use super::fields::{ensure_runtime_settings, network_incompatibility_message};

const PINNED_IMAGE: &str = "registry.example/agent@sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

#[test]
fn kubernetes_accepts_non_root_unrestricted_profile() {
    let target = ExecutionTarget::Kubernetes {
        image: PINNED_IMAGE.to_owned(),
        uid: 10_001,
        gid: 10_001,
    };
    assert_eq!(
        ensure_runtime_settings(&target, &NetworkAccess::Unrestricted),
        Ok(())
    );
}

#[test]
fn kubernetes_rejects_empty_image_root_identity_and_unverified_network_modes() {
    let empty_image = ExecutionTarget::Kubernetes {
        image: "   ".to_owned(),
        uid: 10_001,
        gid: 10_001,
    };
    assert_eq!(
        ensure_runtime_settings(&empty_image, &NetworkAccess::Unrestricted)
            .unwrap_err()
            .0,
        "execution"
    );

    for (uid, gid) in [(0, 10_001), (10_001, 0)] {
        let root_target = ExecutionTarget::Kubernetes {
            image: PINNED_IMAGE.to_owned(),
            uid,
            gid,
        };
        assert_eq!(
            ensure_runtime_settings(&root_target, &NetworkAccess::Unrestricted)
                .unwrap_err()
                .0,
            "execution"
        );
    }

    let valid_target = ExecutionTarget::Kubernetes {
        image: PINNED_IMAGE.to_owned(),
        uid: 10_001,
        gid: 10_001,
    };
    for network in [NetworkAccess::Disabled, NetworkAccess::Loopback] {
        assert_eq!(
            ensure_runtime_settings(&valid_target, &network)
                .unwrap_err()
                .0,
            "network"
        );
    }
}

#[test]
fn libvirt_firecracker_local_and_bwrap_network_rules() {
    let libvirt = ExecutionTarget::Libvirt {
        image: None,
        uid: 1000,
        gid: 1000,
    };
    assert_eq!(
        network_incompatibility_message(&libvirt, &NetworkAccess::Unrestricted),
        None
    );
    assert_eq!(
        network_incompatibility_message(&libvirt, &NetworkAccess::Disabled),
        None
    );
    assert!(
        network_incompatibility_message(&libvirt, &NetworkAccess::Loopback)
            .is_some_and(|msg| msg.contains("loopback") && msg.contains("Bubblewrap"))
    );

    let firecracker = ExecutionTarget::Firecracker {
        image: None,
        uid: 1000,
        gid: 1000,
    };
    assert_eq!(
        ensure_runtime_settings(&firecracker, &NetworkAccess::Unrestricted),
        Ok(())
    );
    assert_eq!(
        ensure_runtime_settings(&firecracker, &NetworkAccess::Disabled),
        Ok(())
    );
    assert_eq!(
        ensure_runtime_settings(&firecracker, &NetworkAccess::Loopback)
            .unwrap_err()
            .0,
        "network"
    );

    let local = ExecutionTarget::Local {
        identity: SessionIdentity::Daemon,
    };
    assert!(
        network_incompatibility_message(&local, &NetworkAccess::Disabled)
            .is_some_and(|msg| msg.contains("Bubblewrap"))
    );
    assert!(
        network_incompatibility_message(&local, &NetworkAccess::Loopback)
            .is_some_and(|msg| msg.contains("Bubblewrap"))
    );

    for net in [
        NetworkAccess::Unrestricted,
        NetworkAccess::Disabled,
        NetworkAccess::Loopback,
        NetworkAccess::Policy {
            id: "pol-1".into(),
            revision: 1,
        },
    ] {
        assert_eq!(
            ensure_runtime_settings(&ExecutionTarget::Bwrap, &net),
            Ok(())
        );
    }
}
