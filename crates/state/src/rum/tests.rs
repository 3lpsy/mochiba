use super::*;

#[test]
fn disabled_rum_reads_only_enablement_and_rejects_malformed_enabled_config() {
    assert!(
        RumConfig::from_lookup(|key| {
            assert_eq!(key, "GATEHOUSE_RUM_ENABLED");
            None
        })
        .unwrap()
        .is_none()
    );
    let valid = |key: &str| match key {
        "GATEHOUSE_RUM_ENABLED" => Some("true".into()),
        "GATEHOUSE_RUM_ORGANIZATION" => Some("test".into()),
        "GATEHOUSE_RUM_CLIENT_TOKEN" => Some("public-rum-token".into()),
        _ => None,
    };
    assert!(RumConfig::from_lookup(valid).unwrap().is_some());
    assert!(
        RumConfig::from_lookup(|key| if key == "GATEHOUSE_RUM_SITE" {
            Some("https://private.invalid/token".into())
        } else {
            valid(key)
        })
        .is_err()
    );
}
