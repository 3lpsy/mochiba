use gatehouse_wire::{EnsureValid, RequestId, TERMINALS_PER_SESSION};
use serde::{Deserialize, Serialize};

pub(crate) const MAX_TABS: usize = 8;
pub(crate) const MAX_AXIS: usize = 5;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Tab {
    pub id: RequestId,
    pub number: usize,
    pub columns: usize,
    pub rows: usize,
    pub panes: Vec<RequestId>,
}
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Layout {
    pub tabs: Vec<Tab>,
    pub active: usize,
    next_number: usize,
}
impl Default for Layout {
    fn default() -> Self {
        let mut layout = Self {
            tabs: Vec::new(),
            active: 0,
            next_number: 1,
        };
        layout.add_tab();
        layout
    }
}
impl Layout {
    pub fn is_valid(&self) -> bool {
        if self.tabs.is_empty()
            || self.tabs.len() > MAX_TABS
            || self.active >= self.tabs.len()
            || self.pane_count() > TERMINALS_PER_SESSION
            || self.next_number > 1_000_000
        {
            return false;
        }
        let mut ids = std::collections::BTreeSet::new();
        let mut numbers = std::collections::BTreeSet::new();
        self.tabs.iter().all(|tab| {
            (1..=MAX_AXIS).contains(&tab.columns)
                && (1..=MAX_AXIS).contains(&tab.rows)
                && tab.panes.len() == tab.columns * tab.rows
                && tab.number > 0
                && tab.number < self.next_number
                && numbers.insert(tab.number)
                && tab.id.ensure_valid().is_ok()
                && ids.insert(tab.id)
                && tab
                    .panes
                    .iter()
                    .all(|id| id.ensure_valid().is_ok() && ids.insert(*id))
        })
    }
    pub fn is_add_allowed(&self) -> bool {
        self.tabs.len() < MAX_TABS && self.pane_count() < TERMINALS_PER_SESSION
    }
    pub fn is_split_allowed(&self, is_column: bool) -> bool {
        let Some(tab) = self.tabs.get(self.active) else {
            return false;
        };
        let (axis, additional) = if is_column {
            (tab.columns, tab.rows)
        } else {
            (tab.rows, tab.columns)
        };
        axis < MAX_AXIS && self.pane_count() + additional <= TERMINALS_PER_SESSION
    }
    pub fn add_tab(&mut self) {
        self.attach(RequestId::new());
    }
    pub fn attach(&mut self, pane: RequestId) {
        if !self.is_add_allowed() {
            return;
        }
        self.tabs.push(Tab {
            id: RequestId::new(),
            number: self.next_number,
            columns: 1,
            rows: 1,
            panes: vec![pane],
        });
        self.next_number += 1;
        self.active = self.tabs.len() - 1;
    }
    pub fn close_tab(&mut self) {
        if self.active < self.tabs.len() {
            self.tabs.remove(self.active);
            self.active = self.active.saturating_sub(1);
        }
    }
    pub fn split(&mut self, is_column: bool) {
        if !self.is_split_allowed(is_column) {
            return;
        }
        let tab = &mut self.tabs[self.active];
        if is_column {
            // Insert a new shell at the end of each row, preserving existing shell positions.
            for row in (0..tab.rows).rev() {
                tab.panes.insert((row + 1) * tab.columns, RequestId::new());
            }
            tab.columns += 1;
        } else {
            tab.panes.extend((0..tab.columns).map(|_| RequestId::new()));
            tab.rows += 1;
        }
    }
    fn pane_count(&self) -> usize {
        self.tabs.iter().map(|tab| tab.panes.len()).sum()
    }
}

#[cfg(test)]
#[path = "layout/tests.rs"]
mod tests;
