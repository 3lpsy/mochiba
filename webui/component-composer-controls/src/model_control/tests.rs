use super::qualified_model;

#[test]
fn model_confirmation_uses_the_session_namespace_and_preserves_upstream_aliases() {
    assert_eq!(
        qualified_model(Some("gatehouse"), " model "),
        "gatehouse/model"
    );
    assert_eq!(
        qualified_model(Some("gatehouse"), "openai/model"),
        "gatehouse/openai/model"
    );
    assert_eq!(
        qualified_model(Some("gatehouse"), "gatehouse/openai/model"),
        "gatehouse/openai/model"
    );
    assert_eq!(qualified_model(None, "openai/model"), "openai/model");
}
