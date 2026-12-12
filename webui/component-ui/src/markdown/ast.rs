//! Structured, XSS-safe Markdown AST with bounded nesting depth.

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use super::inlines::{
    collect_flat_text_until, parse_inlines, parse_list_items, parse_one_inline, parse_table,
};

/// Maximum AST nesting depth to prevent call-stack overflow on untrusted Markdown in WASM32.
pub const MAX_MARKDOWN_DEPTH: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MdInline {
    Text(String),
    Code(String),
    Emphasis(Vec<MdInline>),
    Strong(Vec<MdInline>),
    Strikethrough(Vec<MdInline>),
    Link {
        url: String,
        title: String,
        content: Vec<MdInline>,
    },
    InlineMath(String),
    DisplayMath(String),
    SoftBreak,
    HardBreak,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MdListItem {
    pub checked: Option<bool>,
    pub blocks: Vec<MdBlock>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MdBlock {
    Heading {
        level: u8,
        content: Vec<MdInline>,
    },
    Paragraph(Vec<MdInline>),
    BlockQuote(Vec<MdBlock>),
    List {
        ordered: bool,
        start: u64,
        items: Vec<MdListItem>,
    },
    Table {
        headers: Vec<Vec<MdInline>>,
        rows: Vec<Vec<Vec<MdInline>>>,
    },
    CodeBlock {
        language: String,
        code: String,
    },
    MermaidBlock {
        source: String,
    },
    DisplayMath(String),
    Rule,
}

/// True only for safe external web or mail links without control characters.
pub(crate) fn is_safe_link_url(url: &str) -> bool {
    (url.starts_with("https://") || url.starts_with("http://") || url.starts_with("mailto:"))
        && !url.chars().any(char::is_control)
}

/// Parses Markdown text into a sanitized, depth-bounded structured block AST.
pub fn parse_markdown(text: &str) -> Vec<MdBlock> {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_MATH;
    let events: Vec<Event<'_>> = Parser::new_ext(text, options).collect();
    let mut cursor = 0;
    parse_blocks(&events, &mut cursor, None, 0)
}

#[allow(clippy::too_many_lines)]
pub(super) fn parse_blocks(
    events: &[Event<'_>],
    cursor: &mut usize,
    stop: Option<TagEnd>,
    depth: usize,
) -> Vec<MdBlock> {
    let mut blocks = Vec::new();
    let mut loose_inlines: Vec<MdInline> = Vec::new();

    let flush_loose = |loose: &mut Vec<MdInline>, blocks: &mut Vec<MdBlock>| {
        if !loose.is_empty() {
            blocks.push(MdBlock::Paragraph(std::mem::take(loose)));
        }
    };

    while *cursor < events.len() {
        let event = &events[*cursor];
        if let Some(end_tag) = stop
            && matches!(event, Event::End(tag) if *tag == end_tag)
        {
            *cursor += 1;
            break;
        }
        match event {
            Event::Start(Tag::Paragraph) => {
                flush_loose(&mut loose_inlines, &mut blocks);
                *cursor += 1;
                let content = parse_inlines(events, cursor, TagEnd::Paragraph, depth + 1);
                if content.len() == 1
                    && let MdInline::DisplayMath(expr) = &content[0]
                {
                    blocks.push(MdBlock::DisplayMath(expr.clone()));
                } else {
                    blocks.push(MdBlock::Paragraph(content));
                }
            }
            Event::Start(Tag::Heading { level, .. }) => {
                flush_loose(&mut loose_inlines, &mut blocks);
                let lvl = heading_level_num(*level);
                *cursor += 1;
                let content = parse_inlines(events, cursor, TagEnd::Heading(*level), depth + 1);
                blocks.push(MdBlock::Heading {
                    level: lvl,
                    content,
                });
            }
            Event::Start(Tag::BlockQuote(_)) => {
                flush_loose(&mut loose_inlines, &mut blocks);
                *cursor += 1;
                if depth >= MAX_MARKDOWN_DEPTH {
                    let text = collect_flat_text_until(events, cursor, |tag| {
                        matches!(tag, TagEnd::BlockQuote(_))
                    });
                    if !text.is_empty() {
                        blocks.push(MdBlock::Paragraph(vec![MdInline::Text(text)]));
                    }
                } else {
                    let inner =
                        parse_blocks(events, cursor, Some(TagEnd::BlockQuote(None)), depth + 1);
                    blocks.push(MdBlock::BlockQuote(inner));
                }
            }
            Event::Start(Tag::List(start)) => {
                flush_loose(&mut loose_inlines, &mut blocks);
                let ordered = start.is_some();
                let start_num = start.unwrap_or(1);
                *cursor += 1;
                if depth >= MAX_MARKDOWN_DEPTH {
                    let text = collect_flat_text_until(
                        events,
                        cursor,
                        |tag| matches!(tag, TagEnd::List(ord) if *ord == ordered),
                    );
                    if !text.is_empty() {
                        blocks.push(MdBlock::Paragraph(vec![MdInline::Text(text)]));
                    }
                } else {
                    let items = parse_list_items(events, cursor, ordered, depth + 1);
                    blocks.push(MdBlock::List {
                        ordered,
                        start: start_num,
                        items,
                    });
                }
            }
            Event::Start(Tag::Table(_)) => {
                flush_loose(&mut loose_inlines, &mut blocks);
                *cursor += 1;
                let (headers, rows) = parse_table(events, cursor, depth + 1);
                blocks.push(MdBlock::Table { headers, rows });
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                flush_loose(&mut loose_inlines, &mut blocks);
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => {
                        info.split_whitespace().next().unwrap_or("").to_owned()
                    }
                    CodeBlockKind::Indented => String::new(),
                };
                *cursor += 1;
                let mut code = String::new();
                while *cursor < events.len() {
                    match &events[*cursor] {
                        Event::End(TagEnd::CodeBlock) => {
                            *cursor += 1;
                            break;
                        }
                        Event::Text(t) | Event::Code(t) | Event::Html(t) | Event::InlineHtml(t) => {
                            code.push_str(t);
                            *cursor += 1;
                        }
                        _ => *cursor += 1,
                    }
                }
                if lang.eq_ignore_ascii_case("mermaid") {
                    blocks.push(MdBlock::MermaidBlock { source: code });
                } else {
                    blocks.push(MdBlock::CodeBlock {
                        language: lang,
                        code,
                    });
                }
            }
            Event::DisplayMath(math) => {
                flush_loose(&mut loose_inlines, &mut blocks);
                blocks.push(MdBlock::DisplayMath(math.to_string()));
                *cursor += 1;
            }
            Event::Rule => {
                flush_loose(&mut loose_inlines, &mut blocks);
                blocks.push(MdBlock::Rule);
                *cursor += 1;
            }
            Event::Html(raw) => {
                // Keep raw HTML strictly as escaped literal text (zero script/img execution).
                loose_inlines.push(MdInline::Text(raw.to_string()));
                *cursor += 1;
            }
            Event::End(TagEnd::BlockQuote(_)) if matches!(stop, Some(TagEnd::BlockQuote(_))) => {
                *cursor += 1;
                break;
            }
            _ => {
                if let Some(inline) = parse_one_inline(events, cursor, depth + 1) {
                    loose_inlines.push(inline);
                }
            }
        }
    }
    flush_loose(&mut loose_inlines, &mut blocks);
    blocks
}

const fn heading_level_num(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}
