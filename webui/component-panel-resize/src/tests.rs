use super::model::{Axis, LEFT_MIN, PanelSizes, Viewport, limits};

#[test]
fn desktop_bounds_preserve_conversation_space_and_minimum_panels() {
    for width in [761.0, 1024.0, 1440.0, 2560.0] {
        let viewport = Viewport {
            width,
            height: 900.0,
        };
        let mut sizes = PanelSizes::defaults(viewport);
        sizes.set(Axis::Left, 0.0, viewport);
        assert!((sizes.left - LEFT_MIN).abs() < 0.001);
        for axis in [Axis::Left, Axis::Right] {
            sizes.set(axis, 100_000.0, viewport);
            assert!(sizes.value(axis) <= width * 0.33);
        }
        assert!(width - sizes.left - sizes.right >= width * 0.34 - 0.001);
        sizes.set(Axis::Right, 0.0, viewport);
        assert!((sizes.right - ((width - LEFT_MIN) * 0.24).max(120.0)).abs() < 0.001);
        sizes.set(Axis::Terminal, 100_000.0, viewport);
        assert!((sizes.terminal - 450.0).abs() < 0.001);
    }
}
#[test]
fn persisted_dimensions_are_clamped_after_resize_and_bad_numbers_are_safe() {
    let saved = PanelSizes {
        left: 700.0,
        right: 900.0,
        terminal: 800.0,
    };
    let viewport = Viewport {
        width: 1024.0,
        height: 600.0,
    };
    let mut sizes = saved.clamped(viewport);
    assert!((sizes.left - 337.92).abs() < 0.001);
    assert!((sizes.right - 337.92).abs() < 0.001);
    assert!((sizes.terminal - 300.0).abs() < 0.001);
    sizes.set(Axis::Left, f64::NAN, viewport);
    assert!((sizes.left - LEFT_MIN).abs() < 0.001);
    sizes.set(Axis::Right, f64::INFINITY, viewport);
    assert!((sizes.right - limits(Axis::Right, viewport).0).abs() < 0.001);
    let phone = saved.clamped(Viewport {
        width: 390.0,
        height: 844.0,
    });
    assert!((phone.left - saved.left).abs() < 0.001);
    assert!((phone.right - saved.right).abs() < 0.001);
    assert!((phone.terminal - 422.0).abs() < 0.001);
}
