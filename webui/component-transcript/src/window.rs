use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use dioxus::prelude::*;
use gatehouse_webui_model::EventTimeline;
use gatehouse_wire::{EventEnvelope, SessionId, TurnId};

use crate::delta::MessageStore;
use crate::dom::{measure_and_compensate, read_scroll_metrics};
use crate::presentation::{self, current_status};
use crate::turns;
use crate::virtualize::{
    DEFAULT_TURN_HEIGHT_PX, VIRTUALIZE_THRESHOLD, VirtualRange, compute_window, is_near_bottom,
    plan_load_earlier,
};

#[derive(Clone, PartialEq)]
pub(crate) struct DerivedTranscript {
    pub turns: Vec<turns::Turn>,
    pub ungrouped: Vec<EventEnvelope>,
    pub planning_turns: BTreeSet<TurnId>,
    pub status: Option<&'static str>,
    pub has_events: bool,
    pub is_any_rejected_message: bool,
}

#[derive(Clone)]
pub(crate) struct VirtualWindowState {
    pub is_following: Signal<bool>,
    pub has_unread_below: Signal<bool>,
    pub expanded_earlier: Signal<usize>,
    pub range: Signal<VirtualRange>,
    scroll_metrics: Rc<Cell<(f64, f64)>>,
    measured_heights: Rc<RefCell<BTreeMap<usize, f64>>>,
}

impl VirtualWindowState {
    pub(crate) fn on_scroll(
        &mut self,
        total_turns: usize,
        scroll_top: f64,
        viewport_height: f64,
        scroll_height: f64,
    ) {
        self.scroll_metrics.set((scroll_top, viewport_height));
        let next_following = is_near_bottom(scroll_height, viewport_height, scroll_top);
        if next_following != *self.is_following.peek() {
            self.is_following.set(next_following);
        }
        if next_following && *self.has_unread_below.peek() {
            self.has_unread_below.set(false);
        }
        let expanded = if next_following {
            if *self.expanded_earlier.peek() != 0 {
                self.expanded_earlier.set(0);
            }
            0
        } else {
            *self.expanded_earlier.peek()
        };
        if total_turns > VIRTUALIZE_THRESHOLD {
            let next = compute_window(
                total_turns,
                &self.measured_heights.borrow(),
                scroll_top,
                viewport_height,
                next_following,
                expanded,
            );
            if !next.is_same_window(*self.range.peek()) {
                self.range.set(next);
            }
        }
    }

    pub(crate) fn load_earlier(&mut self, session: SessionId) {
        let dom_metrics = read_scroll_metrics(session);
        let (next_following, next_expanded, next_metrics) = plan_load_earlier(
            self.scroll_metrics.get(),
            dom_metrics,
            *self.is_following.peek(),
            *self.expanded_earlier.peek(),
        );
        self.scroll_metrics.set(next_metrics);
        if next_following != *self.is_following.peek() {
            self.is_following.set(next_following);
        }
        self.expanded_earlier.set(next_expanded);
    }

    pub(crate) fn clamped_range(&self, total_turns: usize) -> VirtualRange {
        if total_turns <= VIRTUALIZE_THRESHOLD {
            VirtualRange {
                start: 0,
                end: total_turns,
                top_spacer_px: 0.0,
                bottom_spacer_px: 0.0,
                hidden_before: 0,
                hidden_after: 0,
            }
        } else {
            let current = (self.range)();
            VirtualRange {
                start: current.start.min(total_turns),
                end: current.end.min(total_turns),
                ..current
            }
        }
    }
}

/// Memoizes turn grouping solely on timeline and messages, never on scroll state.
pub(crate) fn use_derived_transcript(
    timeline: Signal<EventTimeline>,
    messages: Signal<MessageStore>,
) -> Memo<DerivedTranscript> {
    use_memo(move || {
        let events = timeline.read().events().to_vec();
        let has_events = !events.is_empty();
        let planning_turns = presentation::planning_turns(&events);
        let status = current_status(&events);
        let msg_store = messages.read();
        let is_any_rejected_message = msg_store.is_any_rejected();
        let (turns, ungrouped) = turns::group(msg_store.ordered(), events);
        DerivedTranscript {
            turns,
            ungrouped,
            planning_turns,
            status,
            has_events,
            is_any_rejected_message,
        }
    })
}

/// Manages transcript viewport virtualization, DOM height measurement, and scroll anchoring.
pub(crate) fn use_virtual_window(
    session: SessionId,
    timeline: Signal<EventTimeline>,
    derived: Memo<DerivedTranscript>,
) -> VirtualWindowState {
    let is_following = use_signal(|| true);
    let mut has_unread_below = use_signal(|| false);
    let expanded_earlier = use_signal(|| 0_usize);
    let mut range = use_signal(|| VirtualRange {
        start: 0,
        end: 0,
        top_spacer_px: 0.0,
        bottom_spacer_px: 0.0,
        hidden_before: 0,
        hidden_after: 0,
    });
    let scroll_metrics = use_hook(|| Rc::new(Cell::new((0.0_f64, DEFAULT_TURN_HEIGHT_PX * 4.0))));
    let measured_heights = use_hook(|| Rc::new(RefCell::new(BTreeMap::<usize, f64>::new())));
    let last_seen_after = use_hook(|| Rc::new(Cell::new(0_u64)));

    let metrics_w = scroll_metrics.clone();
    let heights_w = measured_heights.clone();
    let seen_after = last_seen_after.clone();
    use_effect(move || {
        let total = derived.read().turns.len();
        let following = is_following();
        let extra = expanded_earlier();
        let after = timeline.read().after();
        let prev_after = seen_after.replace(after);
        if !following && after > prev_after && prev_after > 0 {
            has_unread_below.set(true);
        }
        let (scroll_top, viewport_height) = metrics_w.get();
        let next = compute_window(
            total,
            &heights_w.borrow(),
            scroll_top,
            viewport_height,
            following,
            extra,
        );
        if !next.is_same_window(*range.peek()) {
            range.set(next);
        }
    });

    let metrics_m = scroll_metrics.clone();
    let heights_m = measured_heights.clone();
    use_effect(move || {
        let total = derived.read().turns.len();
        let _ = range();
        let _ = timeline.read().after();
        if total <= VIRTUALIZE_THRESHOLD {
            return;
        }
        let following = *is_following.peek();
        let outcome = {
            let mut map = heights_m.borrow_mut();
            measure_and_compensate(session, total, &mut map, following)
        };
        if let Some(outcome) = outcome
            && outcome.is_changed
        {
            let viewport_height = if outcome.viewport_height > 0.0 {
                outcome.viewport_height
            } else {
                metrics_m.get().1
            };
            metrics_m.set((outcome.scroll_top, viewport_height));
            let next = compute_window(
                total,
                &heights_m.borrow(),
                outcome.scroll_top,
                viewport_height,
                following,
                *expanded_earlier.peek(),
            );
            if !next.is_same_window(*range.peek()) {
                range.set(next);
            }
        }
    });

    VirtualWindowState {
        is_following,
        has_unread_below,
        expanded_earlier,
        range,
        scroll_metrics,
        measured_heights,
    }
}
