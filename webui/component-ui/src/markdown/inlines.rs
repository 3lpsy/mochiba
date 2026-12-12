//! Depth-bounded Markdown list, table, and inline AST parsers.

use pulldown_cmark::{Event, Tag, TagEnd};

use super::ast::{MAX_MARKDOWN_DEPTH, MdInline, MdListItem, is_safe_link_url, parse_blocks};

pub(super) fn parse_list_items(
    events: &[Event<'_>],
    cursor: &mut usize,
    ordered: bool,
    depth: usize,
) -> Vec<MdListItem> {
    let mut items = Vec::new();
    while *cursor < events.len() {
        match &events[*cursor] {
            Event::End(TagEnd::List(ord)) if *ord == ordered => {
                *cursor += 1;
                break;
            }
            Event::Start(Tag::Item) => {
                *cursor += 1;
                let mut checked = None;
                if matches!(events.get(*cursor), Some(Event::TaskListMarker(_)))
                    && let Event::TaskListMarker(state) = events[*cursor]
                {
                    checked = Some(state);
                    *cursor += 1;
                }
                let blocks = parse_blocks(events, cursor, Some(TagEnd::Item), depth + 1);
                items.push(MdListItem { checked, blocks });
            }
            _ => *cursor += 1,
        }
    }
    items
}

pub(super) fn parse_table(
    events: &[Event<'_>],
    cursor: &mut usize,
    depth: usize,
) -> (Vec<Vec<MdInline>>, Vec<Vec<Vec<MdInline>>>) {
    let mut headers = Vec::new();
    let mut rows = Vec::new();
    while *cursor < events.len() {
        match &events[*cursor] {
            Event::End(TagEnd::Table) => {
                *cursor += 1;
                break;
            }
            Event::Start(Tag::TableHead) => {
                *cursor += 1;
                headers = parse_table_cells(events, cursor, TagEnd::TableHead, depth + 1);
            }
            Event::Start(Tag::TableRow) => {
                *cursor += 1;
                rows.push(parse_table_cells(
                    events,
                    cursor,
                    TagEnd::TableRow,
                    depth + 1,
                ));
            }
            _ => *cursor += 1,
        }
    }
    (headers, rows)
}

fn parse_table_cells(
    events: &[Event<'_>],
    cursor: &mut usize,
    stop: TagEnd,
    depth: usize,
) -> Vec<Vec<MdInline>> {
    let mut cells = Vec::new();
    while *cursor < events.len() {
        match &events[*cursor] {
            Event::End(tag) if *tag == stop => {
                *cursor += 1;
                break;
            }
            Event::Start(Tag::TableCell) => {
                *cursor += 1;
                cells.push(parse_inlines(events, cursor, TagEnd::TableCell, depth + 1));
            }
            _ => *cursor += 1,
        }
    }
    cells
}

pub(super) fn parse_inlines(
    events: &[Event<'_>],
    cursor: &mut usize,
    stop: TagEnd,
    depth: usize,
) -> Vec<MdInline> {
    if depth >= MAX_MARKDOWN_DEPTH {
        let flat = collect_flat_text_until(events, cursor, |tag| *tag == stop);
        return if flat.is_empty() {
            Vec::new()
        } else {
            vec![MdInline::Text(flat)]
        };
    }
    let mut out = Vec::new();
    while *cursor < events.len() {
        if matches!(&events[*cursor], Event::End(tag) if *tag == stop) {
            *cursor += 1;
            break;
        }
        if let Some(inline) = parse_one_inline(events, cursor, depth) {
            out.push(inline);
        }
    }
    out
}

pub(super) fn parse_one_inline(
    events: &[Event<'_>],
    cursor: &mut usize,
    depth: usize,
) -> Option<MdInline> {
    let event = events.get(*cursor)?;
    match event {
        Event::Text(t) | Event::Html(t) | Event::InlineHtml(t) => {
            *cursor += 1;
            Some(MdInline::Text(t.to_string()))
        }
        Event::Code(c) => {
            *cursor += 1;
            Some(MdInline::Code(c.to_string()))
        }
        Event::InlineMath(m) => {
            *cursor += 1;
            Some(MdInline::InlineMath(m.to_string()))
        }
        Event::DisplayMath(m) => {
            *cursor += 1;
            Some(MdInline::DisplayMath(m.to_string()))
        }
        Event::SoftBreak => {
            *cursor += 1;
            Some(MdInline::SoftBreak)
        }
        Event::HardBreak => {
            *cursor += 1;
            Some(MdInline::HardBreak)
        }
        Event::Start(Tag::Emphasis) => {
            *cursor += 1;
            let content = parse_inlines(events, cursor, TagEnd::Emphasis, depth + 1);
            Some(MdInline::Emphasis(content))
        }
        Event::Start(Tag::Strong) => {
            *cursor += 1;
            let content = parse_inlines(events, cursor, TagEnd::Strong, depth + 1);
            Some(MdInline::Strong(content))
        }
        Event::Start(Tag::Strikethrough) => {
            *cursor += 1;
            let content = parse_inlines(events, cursor, TagEnd::Strikethrough, depth + 1);
            Some(MdInline::Strikethrough(content))
        }
        Event::Start(Tag::Image { .. }) => {
            // Block remote tracking images: render alt text as emphasis only.
            *cursor += 1;
            let content = parse_inlines(events, cursor, TagEnd::Image, depth + 1);
            Some(MdInline::Emphasis(content))
        }
        Event::Start(Tag::Link {
            dest_url, title, ..
        }) => {
            let url = dest_url.to_string();
            let title = title.to_string();
            *cursor += 1;
            let content = parse_inlines(events, cursor, TagEnd::Link, depth + 1);
            if is_safe_link_url(&url) {
                Some(MdInline::Link {
                    url,
                    title,
                    content,
                })
            } else {
                Some(MdInline::Emphasis(content))
            }
        }
        _ => {
            *cursor += 1;
            None
        }
    }
}

/// Iteratively flattens deeply nested Markdown regions into plain text without recursion.
pub(super) fn collect_flat_text_until(
    events: &[Event<'_>],
    cursor: &mut usize,
    is_stop: impl Fn(&TagEnd) -> bool,
) -> String {
    let mut out = String::new();
    let mut nesting: usize = 0;
    while *cursor < events.len() {
        match &events[*cursor] {
            Event::Start(_) => {
                nesting += 1;
                *cursor += 1;
            }
            Event::End(tag) => {
                *cursor += 1;
                if nesting == 0 {
                    if is_stop(tag) {
                        break;
                    }
                } else {
                    nesting -= 1;
                }
            }
            Event::Text(t) | Event::Code(t) | Event::Html(t) | Event::InlineHtml(t) => {
                out.push_str(t);
                *cursor += 1;
            }
            Event::SoftBreak | Event::HardBreak => {
                out.push(' ');
                *cursor += 1;
            }
            _ => *cursor += 1,
        }
    }
    out
}
