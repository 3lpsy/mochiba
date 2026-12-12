use super::*;
#[test]
fn splits_preserve_shells_and_enforce_both_grid_and_session_limits() {
    let mut layout = Layout::default();
    let original = layout.tabs[0].panes[0];
    for _ in 0..8 {
        layout.split(true);
        layout.split(false);
    }
    assert_eq!((layout.tabs[0].columns, layout.tabs[0].rows), (5, 5));
    assert_eq!(layout.tabs[0].panes.len(), 25);
    assert_eq!(layout.tabs[0].panes[0], original);
    layout.add_tab();
    for _ in 0..8 {
        layout.split(false);
        layout.split(true);
    }
    assert_eq!(layout.pane_count(), TERMINALS_PER_SESSION);
    assert!(!layout.is_add_allowed());
    layout.close_tab();
    assert_eq!(layout.tabs[0].panes[0], original);
    assert!(layout.is_add_allowed());
}
#[test]
fn closing_active_selects_previous_and_never_reuses_ids_or_labels() {
    let mut layout = Layout::default();
    layout.add_tab();
    let removed = layout.tabs[1].id;
    layout.add_tab();
    layout.active = 1;
    layout.close_tab();
    assert_eq!(layout.active, 0);
    assert_eq!(layout.tabs[1].number, 3);
    layout.add_tab();
    assert_eq!(layout.tabs[2].number, 4);
    assert_ne!(layout.tabs[2].id, removed);
    for _ in 0..3 {
        layout.close_tab();
    }
    assert!(layout.tabs.is_empty());
}

#[test]
fn persisted_layout_rejects_invalid_dimensions_duplicates_and_active_indices() {
    let mut layout = Layout::default();
    layout.split(true);
    let roundtrip: Layout = serde_json::from_str(&serde_json::to_string(&layout).unwrap()).unwrap();
    assert!(roundtrip.is_valid());
    assert_eq!(roundtrip.tabs[0].panes, layout.tabs[0].panes);
    layout.tabs[0].rows = usize::MAX;
    assert!(!layout.is_valid());
    layout.tabs[0].rows = 1;
    layout.active = 2;
    assert!(!layout.is_valid());
    layout.active = 0;
    layout.tabs[0].panes[1] = layout.tabs[0].panes[0];
    assert!(!layout.is_valid());
}
