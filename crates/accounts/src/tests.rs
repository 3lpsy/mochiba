use crate::ApiTokens as _;
use gatehouse_wire::ActorId;
use mochiba_state::{Gatehouse, Principal};
use std::sync::Arc;

pub(crate) async fn fixture() -> (tempfile::TempDir, Gatehouse, Principal, String) {
    let directory = tempfile::tempdir().unwrap();
    let authority = gatehouse_identity::IdentityAuthority::load_or_create(
        directory.path().join("identity"),
        mochiba_state::now(),
    )
    .unwrap();
    let server = Gatehouse::new(
        gatehouse_store::Store::connect("sqlite::memory:")
            .await
            .unwrap(),
        Arc::new(authority),
    );
    let actor = ActorId::new();
    let token = "a".repeat(64);
    server.bootstrap(actor, &token).await.unwrap();
    let principal = server.authenticate(&token).await.unwrap();
    (directory, server, principal, token)
}
