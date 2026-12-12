use super::is_visible;
use gatehouse_webui_api::{CredentialMetadata, CredentialRecord, Delivery};
use gatehouse_wire::{CredentialOwner, CredentialPurpose};

#[test]
fn unconfigured_and_mixed_credentials_remain_manageable() {
    let mut record = CredentialRecord {
        source: None,
        revision: 1,
        version: 1,
        metadata: CredentialMetadata {
            git: None,
            ai: None,
            id: "legacy".into(),
            label: "Legacy credential".into(),
            owner: CredentialOwner::Server,
            is_active: false,
            allowed_profiles: vec![],
            allowed_harnesses: vec![],
            allowed_environment_names: vec![],
            allowed_deliveries: vec![],
        },
    };
    assert!(is_visible(&record, true));
    assert!(!is_visible(&record, false));
    record.metadata.allowed_deliveries.push(Delivery {
        purpose: CredentialPurpose::HarnessEnvironment,
        recipient: "provider".into(),
    });
    assert!(!is_visible(&record, true));
    assert!(is_visible(&record, false));
    record.metadata.allowed_deliveries.push(Delivery {
        purpose: CredentialPurpose::RegistryPull,
        recipient: "registry.example.com".into(),
    });
    assert!(is_visible(&record, true));
    assert!(is_visible(&record, false));
}
