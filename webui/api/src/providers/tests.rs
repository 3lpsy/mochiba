use super::AccountResponse;
use serde_json::json;

#[test]
fn usability_projection_defaults_closed_and_never_enters_account_writes() {
    let mut response = json!({"revision":1,"value":{"id":"account","label":"Account","provider_id":"provider","owner":{"type":"server"},"enabled":true,"credential_id":"key","allowed_profiles":[]}});
    let denied: AccountResponse = serde_json::from_value(response.clone()).unwrap();
    assert!(!denied.record().value.is_credential_usable);
    response["is_credential_usable"] = json!(true);
    let allowed: AccountResponse = serde_json::from_value(response).unwrap();
    let record = allowed.record();
    assert!(record.value.is_credential_usable);
    assert!(
        serde_json::to_value(record.value)
            .unwrap()
            .get("is_credential_usable")
            .is_none()
    );
}
