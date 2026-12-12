use std::collections::BTreeMap;

/// Conversations with at most this many turns render directly with zero spacer overhead.
pub(crate) const VIRTUALIZE_THRESHOLD: usize = 30;
/// Number of most-recent turns pinned when following the tail of a long conversation.
pub(crate) const PINNED_RECENT_TURNS: usize = 24;
/// Extra turns rendered above and below the viewport to absorb smooth scrolling.
pub(crate) const OVERSCAN_TURNS: usize = 6;
/// Default height estimate in CSS pixels for turns not yet measured in the DOM.
pub(crate) const DEFAULT_TURN_HEIGHT_PX: f64 = 180.0;
/// Distance from the scroll bottom within which auto-follow stays engaged.
pub(crate) const FOLLOW_THRESHOLD_PX: f64 = 80.0;
/// Incremental batch size when the operator clicks "Load earlier turns".
pub(crate) const LOAD_EARLIER_STEP: usize = 24;

/// Rendered slice and spacer dimensions for the transcript viewport.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct VirtualRange {
    pub start: usize,
    pub end: usize,
    pub top_spacer_px: f64,
    pub bottom_spacer_px: f64,
    pub hidden_before: usize,
    pub hidden_after: usize,
}

impl VirtualRange {
    pub(crate) fn is_same_window(self, other: Self) -> bool {
        self.start == other.start
            && self.end == other.end
            && self.hidden_before == other.hidden_before
            && self.hidden_after == other.hidden_after
            && (self.top_spacer_px - other.top_spacer_px).abs() < 0.5
            && (self.bottom_spacer_px - other.bottom_spacer_px).abs() < 0.5
    }
}

/// Returns the measured height for `index`, or [`DEFAULT_TURN_HEIGHT_PX`] if unmeasured.
pub(crate) fn turn_height(index: usize, heights: &BTreeMap<usize, f64>) -> f64 {
    heights
        .get(&index)
        .copied()
        .filter(|h| h.is_finite() && *h > 1.0)
        .unwrap_or(DEFAULT_TURN_HEIGHT_PX)
}

/// Sums the estimated or measured heights of turns `[0..index)`.
pub(crate) fn prefix_height(index: usize, heights: &BTreeMap<usize, f64>) -> f64 {
    (0..index).map(|i| turn_height(i, heights)).sum()
}

/// Computes the rendered turn window and top/bottom spacer heights.
pub(crate) fn compute_window(
    total: usize,
    heights: &BTreeMap<usize, f64>,
    scroll_top: f64,
    viewport_height: f64,
    is_following: bool,
    expanded_earlier: usize,
) -> VirtualRange {
    if total <= VIRTUALIZE_THRESHOLD {
        return VirtualRange {
            start: 0,
            end: total,
            top_spacer_px: 0.0,
            bottom_spacer_px: 0.0,
            hidden_before: 0,
            hidden_after: 0,
        };
    }

    let (start, end) = if is_following {
        let visible = PINNED_RECENT_TURNS.saturating_add(expanded_earlier);
        (total.saturating_sub(visible), total)
    } else {
        let clamped_top = scroll_top.max(0.0);
        let viewport_bottom = clamped_top + viewport_height.max(DEFAULT_TURN_HEIGHT_PX);
        let mut cursor = 0.0_f64;
        let mut first_visible = None;
        let mut last_visible = total;
        for index in 0..total {
            let h = turn_height(index, heights);
            let next = cursor + h;
            if first_visible.is_none() && next > clamped_top {
                first_visible = Some(index);
            }
            if cursor >= viewport_bottom {
                last_visible = index;
                break;
            }
            cursor = next;
        }
        let first = first_visible.unwrap_or_else(|| total.saturating_sub(1));
        let last = last_visible.max(first.saturating_add(1)).min(total);
        let start = first.saturating_sub(OVERSCAN_TURNS.saturating_add(expanded_earlier));
        let end = last.saturating_add(OVERSCAN_TURNS).min(total);
        (start, end)
    };

    let top_spacer_px = prefix_height(start, heights);
    let bottom_spacer_px: f64 = (end..total).map(|i| turn_height(i, heights)).sum();
    VirtualRange {
        start,
        end,
        top_spacer_px,
        bottom_spacer_px,
        hidden_before: start,
        hidden_after: total.saturating_sub(end),
    }
}

/// Returns the first turn index whose bottom extends past `scroll_top`.
pub(crate) fn anchor_turn_index(
    total: usize,
    heights: &BTreeMap<usize, f64>,
    scroll_top: f64,
) -> usize {
    let target = scroll_top.max(0.0);
    let mut cursor = 0.0_f64;
    for index in 0..total {
        cursor += turn_height(index, heights);
        if cursor > target {
            return index;
        }
    }
    total.saturating_sub(1)
}

/// Computes `scrollTop` delta needed to keep the user's reading position anchored.
pub(crate) fn scroll_anchor_delta(
    prev_offset_px: f64,
    next_offset_px: f64,
    is_following: bool,
) -> f64 {
    if is_following {
        0.0
    } else {
        next_offset_px - prev_offset_px
    }
}

/// Reports whether the scroll position is within the auto-follow bottom margin.
pub(crate) fn is_near_bottom(scroll_height: f64, client_height: f64, scroll_top: f64) -> bool {
    (scroll_height - client_height) - scroll_top < FOLLOW_THRESHOLD_PX
}

/// Resolves next `(is_following, expanded_earlier, scroll_metrics)` when loading earlier turns.
pub(crate) fn plan_load_earlier(
    current_metrics: (f64, f64),
    dom_metrics: Option<(f64, f64)>,
    was_following: bool,
    expanded_earlier: usize,
) -> (bool, usize, (f64, f64)) {
    let metrics = dom_metrics
        .filter(|(_, vh)| *vh > 0.0)
        .unwrap_or(current_metrics);
    let next_expanded = expanded_earlier.saturating_add(LOAD_EARLIER_STEP);
    // Keep tail-anchored expansion if clicked before any scroll event populated scroll_top.
    let next_following = was_following && metrics.0 <= 0.0;
    (next_following, next_expanded, metrics)
}
