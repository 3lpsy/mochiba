use dioxus::prelude::*;

use crate::tool_groups::{
    TOOL_GROUP_PAGE_SIZE, TOOL_OUTPUT_PREVIEW_BYTES, ToolEntry, ToolGroup, truncate_output_preview,
};

#[component]
pub(crate) fn ToolItem(tool: ToolEntry) -> Element {
    let mut is_full_output = use_signal(|| false);
    let class = if tool.is_success == Some(false) {
        "tool tool-failed"
    } else {
        "tool"
    };
    let status_prefix = match tool.is_success {
        Some(false) => "Failed · ",
        None => "Working · ",
        Some(true) => "",
    };

    rsx! {
        details {
            class: "{class}",
            open: tool.is_success == Some(false),
            summary {
                "{status_prefix}{tool.name}"
                if let Some(summary) = tool.summary {
                    span { " · {summary}" }
                }
            }
            if let Some(output) = tool.output {
                ToolOutputPreview {
                    output,
                    is_full: is_full_output(),
                    onexpand: move |()| is_full_output.set(true),
                }
            }
        }
    }
}

#[component]
fn ToolOutputPreview(output: String, is_full: bool, onexpand: EventHandler<()>) -> Element {
    if is_full {
        return rsx! {
            pre { tabindex: 0, "{output}" }
        };
    }
    let (preview, is_truncated) = truncate_output_preview(&output, TOOL_OUTPUT_PREVIEW_BYTES);
    let total_kib = output.len().div_ceil(1024);
    rsx! {
        pre { tabindex: 0, "{preview}" }
        if is_truncated {
            button {
                r#type: "button",
                class: "button-link tool-output-expand",
                onclick: move |_| onexpand.call(()),
                "Show full output ({total_kib} KiB)"
            }
        }
    }
}

#[component]
pub(crate) fn ToolGroupView(group: ToolGroup) -> Element {
    let mut visible_limit = use_signal(|| TOOL_GROUP_PAGE_SIZE);
    let is_auto_open = group.is_auto_open();
    let label = group.summary_label();
    let (indices, hidden) = group.visible_indices(visible_limit());

    rsx! {
        details {
            class: if group.failed_count() > 0 { "tool-group tool-group-failed" } else { "tool-group" },
            open: is_auto_open,
            summary { "{label}" }
            div { class: "tool-group-items",
                for idx in indices {
                    if let Some(tool) = group.tools.get(idx) {
                        ToolItem { key: "{tool.id}-{idx}", tool: tool.clone() }
                    }
                }
                if hidden > 0 {
                    button {
                        r#type: "button",
                        class: "button-link tool-group-more",
                        onclick: move |_| visible_limit.set(visible_limit().saturating_add(TOOL_GROUP_PAGE_SIZE)),
                        "Show {hidden} more tools"
                    }
                }
            }
        }
    }
}
