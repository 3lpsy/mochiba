use std::collections::BTreeSet;

use gatehouse_wire::HarnessEvent;

use crate::presentation::Block;

/// Maximum number of tool rows rendered per expansion batch inside a [`ToolGroup`].
pub(crate) const TOOL_GROUP_PAGE_SIZE: usize = 20;
/// Maximum byte length shown inline for a tool output preview before expanding.
pub(crate) const TOOL_OUTPUT_PREVIEW_BYTES: usize = 16 * 1024;

/// Single tool invocation extracted from a turn's presentation blocks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ToolEntry {
    pub id: String,
    pub name: String,
    pub summary: Option<String>,
    pub output: Option<String>,
    pub is_success: Option<bool>,
}

/// Consecutive run of two or more tool invocations rendered under one collapsible summary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ToolGroup {
    pub tools: Vec<ToolEntry>,
}

impl ToolGroup {
    /// Auto-opens while any tool is running or failed; collapses once all tools succeed.
    pub(crate) fn is_auto_open(&self) -> bool {
        self.tools.iter().any(|tool| tool.is_success != Some(true))
    }

    pub(crate) fn running_count(&self) -> usize {
        self.tools
            .iter()
            .filter(|tool| tool.is_success.is_none())
            .count()
    }

    pub(crate) fn failed_count(&self) -> usize {
        self.tools
            .iter()
            .filter(|tool| tool.is_success == Some(false))
            .count()
    }

    /// Formats a concise group header without em dashes.
    pub(crate) fn summary_label(&self) -> String {
        let total = self.tools.len();
        let running = self.running_count();
        let failed = self.failed_count();
        match (running, failed) {
            (0, 0) => format!("{total} tool calls"),
            (r, 0) => format!("{total} tool calls ({r} running)"),
            (0, f) => format!("{total} tool calls ({f} failed)"),
            (r, f) => format!("{total} tool calls ({r} running, {f} failed)"),
        }
    }

    /// Selects up to `limit` tool indices, surfacing running, failed, and recent tools first.
    pub(crate) fn visible_indices(&self, limit: usize) -> (Vec<usize>, usize) {
        let total = self.tools.len();
        let cap = limit.max(1).min(total);
        if cap >= total {
            return ((0..total).collect(), 0);
        }
        let mut selected = BTreeSet::new();
        for (idx, tool) in self.tools.iter().enumerate() {
            if tool.is_success != Some(true) {
                selected.insert(idx);
                if selected.len() >= cap {
                    break;
                }
            }
        }
        for idx in (0..total).rev() {
            if selected.len() >= cap {
                break;
            }
            selected.insert(idx);
        }
        let hidden = total.saturating_sub(selected.len());
        (selected.into_iter().collect(), hidden)
    }
}

/// Display block with consecutive tool calls grouped while preserving isolated tools standalone.
pub(crate) enum DisplayBlock {
    Text(String),
    Plan(String),
    Reasoning(String),
    Event(HarnessEvent),
    Tool(ToolEntry),
    ToolGroup(ToolGroup),
}

/// Collapses runs of two or more consecutive [`Block::Tool`] items into [`DisplayBlock::ToolGroup`].
pub(crate) fn group_blocks(blocks: Vec<Block>) -> Vec<DisplayBlock> {
    let mut output = Vec::with_capacity(blocks.len());
    let mut pending_tools: Vec<ToolEntry> = Vec::new();
    for block in blocks {
        match block {
            Block::Tool {
                id,
                name,
                summary,
                output: tool_output,
                is_success,
            } => pending_tools.push(ToolEntry {
                id,
                name,
                summary,
                output: tool_output,
                is_success,
            }),
            other => {
                flush_tools(&mut pending_tools, &mut output);
                output.push(match other {
                    Block::Text(text) => DisplayBlock::Text(text),
                    Block::Plan(text) => DisplayBlock::Plan(text),
                    Block::Reasoning(text) => DisplayBlock::Reasoning(text),
                    Block::Event(event) => DisplayBlock::Event(event),
                    Block::Tool { .. } => unreachable!(),
                });
            }
        }
    }
    flush_tools(&mut pending_tools, &mut output);
    output
}

fn flush_tools(pending: &mut Vec<ToolEntry>, output: &mut Vec<DisplayBlock>) {
    match pending.len() {
        0 => {}
        1 => {
            if let Some(single) = pending.pop() {
                output.push(DisplayBlock::Tool(single));
            }
        }
        _ => {
            let tools = std::mem::take(pending);
            output.push(DisplayBlock::ToolGroup(ToolGroup { tools }));
        }
    }
}

/// Truncates `output` to at most `max_bytes` on a UTF-8 char boundary.
pub(crate) fn truncate_output_preview(output: &str, max_bytes: usize) -> (&str, bool) {
    if output.len() <= max_bytes {
        return (output, false);
    }
    let mut cut = max_bytes;
    while cut > 0 && !output.is_char_boundary(cut) {
        cut -= 1;
    }
    (&output[..cut], true)
}
