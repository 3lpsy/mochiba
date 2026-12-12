use super::history::session_from_path;
use gatehouse_wire::SessionId;
#[test]
fn only_exact_session_routes_select_a_session() {
    let id = SessionId::new();
    assert_eq!(session_from_path(&format!("/sessions/{id}")), Some(id));
    for path in [
        "/",
        "/settings",
        "/sessions/",
        "/sessions/not-a-session",
        "/sessions/../settings",
    ] {
        assert_eq!(session_from_path(path), None);
    }
    assert_eq!(session_from_path(&format!("/sessions/{id}/private")), None);
}
