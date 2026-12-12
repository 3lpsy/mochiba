use std::collections::BTreeMap;

use gatehouse_wire::SessionId;
use wasm_bindgen::JsCast as _;

use crate::virtualize::{anchor_turn_index, prefix_height, scroll_anchor_delta};

/// Measured height change and post-compensation scroll metrics from the transcript container.
#[derive(Debug, Clone, Copy)]
pub(crate) struct MeasureOutcome {
    pub is_changed: bool,
    pub scroll_top: f64,
    pub viewport_height: f64,
}

/// Reads the live `(scroll_top, client_height)` of the transcript container if mounted.
pub(crate) fn read_scroll_metrics(session: SessionId) -> Option<(f64, f64)> {
    let element = transcript_element(session)?;
    Some((
        f64::from(element.scroll_top()),
        f64::from(element.client_height()),
    ))
}

/// Scrolls the transcript container to the latest message at the bottom.
pub(crate) fn scroll_to_bottom(session: SessionId) {
    if let Some(element) = transcript_element(session) {
        element.set_scroll_top(element.scroll_height());
    }
}

/// Measures rendered `.conversation-turn[data-turn-index]` heights and compensates scroll anchor.
pub(crate) fn measure_and_compensate(
    session: SessionId,
    total_turns: usize,
    heights: &mut BTreeMap<usize, f64>,
    is_following: bool,
) -> Option<MeasureOutcome> {
    let element = transcript_element(session)?;
    let nodes = element
        .query_selector_all(".conversation-turn[data-turn-index]")
        .ok()?;
    let scroll_top = f64::from(element.scroll_top());
    let viewport_height = f64::from(element.client_height());
    let anchor = anchor_turn_index(total_turns, heights, scroll_top);
    let prev_offset = prefix_height(anchor, heights);

    let mut is_changed = false;
    let count = nodes.length();
    for idx in 0..count {
        let Some(node) = nodes.item(idx) else {
            continue;
        };
        let Ok(el) = node.dyn_into::<web_sys::Element>() else {
            continue;
        };
        let Some(turn_idx) = el
            .get_attribute("data-turn-index")
            .and_then(|raw| raw.parse::<usize>().ok())
        else {
            continue;
        };
        let measured = el.get_bounding_client_rect().height();
        if measured.is_finite() && measured > 1.0 {
            let previous = heights.get(&turn_idx).copied().unwrap_or(0.0);
            if (measured - previous).abs() >= 1.0 {
                heights.insert(turn_idx, measured);
                is_changed = true;
            }
        }
    }

    let mut final_scroll_top = scroll_top;
    if is_changed {
        let next_offset = prefix_height(anchor, heights);
        let delta = scroll_anchor_delta(prev_offset, next_offset, is_following);
        if delta.abs() >= 1.0 {
            let compensated = (scroll_top + delta).max(0.0);
            #[allow(clippy::cast_possible_truncation)]
            let adjusted = compensated as i32;
            element.set_scroll_top(adjusted);
            final_scroll_top = f64::from(adjusted);
        }
    }
    Some(MeasureOutcome {
        is_changed,
        scroll_top: final_scroll_top,
        viewport_height,
    })
}

fn transcript_element(session: SessionId) -> Option<web_sys::Element> {
    web_sys::window()
        .and_then(|window| window.document())
        .and_then(|document| document.get_element_by_id(&format!("transcript-{session}")))
}
