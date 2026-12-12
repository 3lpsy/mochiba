use super::*;
use crate::Error;
use gatehouse_wire::{ActorId, ProfileId};
use serde_json::json;

#[test]
fn repository_credentials_require_exact_actor_profile_repository_and_action() {
    let actor = ActorId::new();
    let profile = ProfileId::new();
    let repo = "https://git.example.org/team/repo.git";
    let row = json!({"kind":"forgejo","repository":repo,"api":"https://git.example.org/api/v1/repos/team/repo","actor":actor,"profile":profile,"permissions":["read"],"api_token_file":"/run/secrets/repo"});
    let registry = Registry::parse(&serde_json::to_vec(&[&row]).unwrap()).unwrap();
    assert!(registry.connection(ActorId::new(), profile, repo).is_none());
    assert!(registry.connection(actor, ProfileId::new(), repo).is_none());
    assert!(
        registry
            .connection(actor, profile, "https://git.example.org/team/other.git")
            .is_none()
    );
    assert!(matches!(
        registry
            .connection(actor, profile, repo)
            .unwrap()
            .push_token(),
        Err(Error::Denied)
    ));
    let mut invalid = row.clone();
    invalid["api"] = json!("http://git.example.org/repo");
    assert!(Registry::parse(&serde_json::to_vec(&[invalid]).unwrap()).is_err());
    assert!(Registry::parse(&serde_json::to_vec(&[&row, &row]).unwrap()).is_err());
}
