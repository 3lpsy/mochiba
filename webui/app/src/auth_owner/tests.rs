use super::*;

fn state() -> AuthState {
    serde_json::from_value(serde_json::json!({
        "principal":{"actor_id":gatehouse_wire::ActorId::new(),"is_admin":false,"profiles":[],"targets":[]},
        "csrf_token":"test-token", "rum":null,
    })).unwrap()
}

#[test]
fn stale_login_and_cancel_cannot_replace_a_new_session() {
    let owner = AuthOwner::default();
    let stale = owner.begin();
    let current = owner.begin();
    assert!(stale.accept(state()).is_none());
    assert!(current.accept(state()).is_some());
    let generation = owner.generation();
    assert!(!owner.ensure_invalidated_if(generation.wrapping_sub(1)));
    assert_eq!(owner.generation(), generation);
    let cancelled = owner.begin();
    drop(cancelled);
    assert_eq!(owner.generation(), generation + 2);
}

#[test]
fn stale_logout_and_401_cannot_clear_a_replacement_account() {
    let owner = AuthOwner::default();
    assert!(owner.begin().accept(state()).is_some());
    let previous = owner.generation();
    let logout = owner.begin_logout(previous).unwrap();
    assert!(owner.begin().accept(state()).is_some());
    let current = owner.generation();
    assert!(!logout.ensure_completed());
    assert!(!owner.ensure_invalidated_if(previous));
    assert_eq!(owner.generation(), current);
    assert!(owner.begin_logout(current).unwrap().ensure_completed());
}
