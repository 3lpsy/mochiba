use super::{Route, parse};
use gatehouse_wire::ProfileId;
#[test]
fn profile_pages_roundtrip_and_reject_invalid_ids() {
    for route in [
        Route::Page("appearance".into()),
        Route::Page("keybindings".into()),
        Route::Page("profiles".into()),
        Route::Page("agent-tools".into()),
        Route::Explain("agent-tools".into()),
        Route::Page("skills".into()),
        Route::Page("assets".into()),
        Route::Page("secrets".into()),
        Route::Record {
            page: "me".into(),
            id: "info".into(),
        },
        Route::Record {
            page: "me".into(),
            id: "security".into(),
        },
        Route::NewProfile,
        Route::Record {
            page: "providers".into(),
            id: "new".into(),
        },
        Route::Record {
            page: "accounts".into(),
            id: "account_one".into(),
        },
        Route::EditProfile(ProfileId::new()),
    ] {
        assert_eq!(parse(&route.path()), Some(route));
    }
    assert_eq!(parse("/settings/profiles/not-a-profile"), None);
    assert_eq!(parse("/settings/profiles/new/extra"), None);
    assert_eq!(parse("/settings/accounts/a/b"), None);
    assert_eq!(parse("/settings/appearance/edit"), None);
    assert_eq!(parse("/settings/keybindings/edit"), None);
    assert_eq!(parse("/explain/keybindings"), None);
    assert_eq!(parse("/settings/providers/%2f"), None);
    assert_eq!(parse("/settings/me/not-a-tab"), None);
    assert_eq!(parse("/sessions/anything"), None);
}

#[test]
fn management_details_edit_and_explanations_have_distinct_routes() {
    for page in [
        "workspaces",
        "git-connections",
        "networking",
        "mcp-servers",
        "accounts",
        "providers",
        "credentials",
        "skills",
        "secrets",
        "assets",
        "users",
        "teams",
        "ratecards",
        "machines",
    ] {
        for route in [
            Route::Page(page.into()),
            Route::Record {
                page: page.into(),
                id: "new".into(),
            },
            Route::Record {
                page: page.into(),
                id: "example".into(),
            },
            Route::EditRecord {
                page: page.into(),
                id: "example".into(),
            },
            Route::Explain(page.into()),
        ] {
            assert_eq!(parse(&route.path()), Some(route));
        }
        assert_eq!(parse(&format!("/settings/{page}/new/edit")), None);
        assert_eq!(parse(&format!("/settings/{page}/example/edit/other")), None);
    }
    let id = ProfileId::new();
    assert_eq!(
        parse(&format!("/settings/profiles/{id}")),
        Some(Route::ViewProfile(id))
    );
    assert_eq!(
        parse(&format!("/settings/profiles/{id}/edit")),
        Some(Route::EditProfile(id))
    );
    assert_eq!(parse("/settings/me/security/edit"), None);
    assert_eq!(parse("/explain/unknown"), None);
    assert_eq!(parse("/explain/profiles/extra"), None);
}

#[test]
fn network_record_prefix_preserves_maximum_catalog_id() {
    let route = Route::Record {
        page: "networking".into(),
        id: format!("policy-{}", "a".repeat(128)),
    };
    assert_eq!(parse(&route.path()), Some(route));
    assert_eq!(
        parse(&format!("/settings/networking/policy-{}", "a".repeat(129))),
        None
    );
}

#[test]
fn runtime_inventory_is_read_only_and_has_known_detail_routes() {
    for path in [
        "/settings/runtimes",
        "/settings/runtimes/local",
        "/settings/runtimes/kubernetes",
        "/settings/runtimes/firecracker",
        "/settings/runtimes/libvirt",
        "/explain/runtimes",
    ] {
        assert!(parse(path).is_some());
    }
    for path in [
        "/settings/runtimes/new",
        "/settings/runtimes/local/edit",
        "/settings/runtimes/unknown",
    ] {
        assert!(parse(path).is_none());
    }
}
