//! Structured Dioxus Markdown renderer with syntax-highlighted `CodeBlock`, Mermaid, and `MathML`.

use dioxus::prelude::*;
use mochiba_webui_component_mermaid::MermaidBlock;

use crate::markdown::ast::{MdBlock, MdInline, parse_markdown};
use crate::markdown::code_block::CodeBlock;
use crate::markdown::math::latex_to_mathml;

/// Safe structured Markdown renderer for assistant replies, plans, and workspace `.md` tabs.
#[component]
pub fn Markdown(text: String) -> Element {
    let blocks = parse_markdown(&text);
    rsx! {
        div { class: "markdown prose",
            {render_blocks(&blocks)}
        }
    }
}

#[allow(clippy::too_many_lines)]
fn render_blocks(blocks: &[MdBlock]) -> Element {
    rsx! {
        for (idx, block) in blocks.iter().enumerate() {
            match block {
                MdBlock::Heading { level, content } => match level {
                    1 => rsx! { h1 { key: "h1-{idx}", {render_inlines(content)} } },
                    2 => rsx! { h2 { key: "h2-{idx}", {render_inlines(content)} } },
                    3 => rsx! { h3 { key: "h3-{idx}", {render_inlines(content)} } },
                    4 => rsx! { h4 { key: "h4-{idx}", {render_inlines(content)} } },
                    5 => rsx! { h5 { key: "h5-{idx}", {render_inlines(content)} } },
                    _ => rsx! { h6 { key: "h6-{idx}", {render_inlines(content)} } },
                },
                MdBlock::Paragraph(inlines) => rsx! {
                    p { key: "p-{idx}", {render_inlines(inlines)} }
                },
                MdBlock::BlockQuote(inner) => rsx! {
                    blockquote { key: "bq-{idx}", {render_blocks(inner)} }
                },
                MdBlock::List {
                    ordered,
                    start,
                    items,
                } => {
                    if *ordered {
                        rsx! {
                            ol { key: "ol-{idx}", start: "{start}",
                                for (item_idx, item) in items.iter().enumerate() {
                                    li { key: "li-{item_idx}",
                                        if let Some(checked) = item.checked {
                                            input {
                                                class: "md-task-box",
                                                r#type: "checkbox",
                                                checked,
                                                disabled: true,
                                            }
                                        }
                                        {render_blocks(&item.blocks)}
                                    }
                                }
                            }
                        }
                    } else {
                        rsx! {
                            ul { key: "ul-{idx}",
                                for (item_idx, item) in items.iter().enumerate() {
                                    li {
                                        key: "li-{item_idx}",
                                        class: if item.checked.is_some() { "md-task-item" } else { "" },
                                        if let Some(checked) = item.checked {
                                            input {
                                                class: "md-task-box",
                                                r#type: "checkbox",
                                                checked,
                                                disabled: true,
                                            }
                                        }
                                        {render_blocks(&item.blocks)}
                                    }
                                }
                            }
                        }
                    }
                }
                MdBlock::Table { headers, rows } => rsx! {
                    div { key: "tbl-{idx}", class: "markdown-table-wrap",
                        table {
                            if !headers.is_empty() {
                                thead {
                                    tr {
                                        for (c_idx, cell) in headers.iter().enumerate() {
                                            th { key: "th-{c_idx}", {render_inlines(cell)} }
                                        }
                                    }
                                }
                            }
                            tbody {
                                for (r_idx, row) in rows.iter().enumerate() {
                                    tr { key: "tr-{r_idx}",
                                        for (c_idx, cell) in row.iter().enumerate() {
                                            td { key: "td-{c_idx}", {render_inlines(cell)} }
                                        }
                                    }
                                }
                            }
                        }
                    }
                },
                MdBlock::CodeBlock { language, code } => rsx! {
                    CodeBlock {
                        key: "code-{idx}",
                        language: language.clone(),
                        code: code.clone(),
                    }
                },
                MdBlock::MermaidBlock { source } => rsx! {
                    MermaidBlock {
                        key: "mermaid-{idx}",
                        source: source.clone(),
                    }
                },
                MdBlock::DisplayMath(latex) => {
                    if let Some(mathml) = latex_to_mathml(latex, true) {
                        rsx! {
                            div {
                                key: "math-{idx}",
                                class: "md-math-block",
                                dangerous_inner_html: "{mathml}",
                            }
                        }
                    } else {
                        rsx! {
                            pre { key: "math-fb-{idx}", class: "md-math-fallback",
                                code { "{latex}" }
                            }
                        }
                    }
                }
                MdBlock::Rule => rsx! { hr { key: "hr-{idx}" } },
            }
        }
    }
}

fn render_inlines(inlines: &[MdInline]) -> Element {
    rsx! {
        for (idx, inline) in inlines.iter().enumerate() {
            match inline {
                MdInline::Text(text) => rsx! { "{text}" },
                MdInline::Code(code) => rsx! { code { key: "ic-{idx}", "{code}" } },
                MdInline::Emphasis(inner) => rsx! { em { key: "em-{idx}", {render_inlines(inner)} } },
                MdInline::Strong(inner) => rsx! { strong { key: "st-{idx}", {render_inlines(inner)} } },
                MdInline::Strikethrough(inner) => rsx! { del { key: "del-{idx}", {render_inlines(inner)} } },
                MdInline::Link {
                    url,
                    title,
                    content,
                } => rsx! {
                    a {
                        key: "a-{idx}",
                        href: "{url}",
                        title: "{title}",
                        target: "_blank",
                        rel: "noopener noreferrer",
                        {render_inlines(content)}
                    }
                },
                MdInline::InlineMath(latex) => {
                    if let Some(mathml) = latex_to_mathml(latex, false) {
                        rsx! {
                            span {
                                key: "im-{idx}",
                                class: "md-math-inline",
                                dangerous_inner_html: "{mathml}",
                            }
                        }
                    } else {
                        rsx! {
                            code { key: "im-fb-{idx}", class: "md-math-fallback", "{latex}" }
                        }
                    }
                }
                MdInline::DisplayMath(latex) => {
                    if let Some(mathml) = latex_to_mathml(latex, true) {
                        rsx! {
                            span {
                                key: "dm-{idx}",
                                class: "md-math-block",
                                dangerous_inner_html: "{mathml}",
                            }
                        }
                    } else {
                        rsx! {
                            code { key: "dm-fb-{idx}", class: "md-math-fallback", "{latex}" }
                        }
                    }
                }
                MdInline::SoftBreak => rsx! { " " },
                MdInline::HardBreak => rsx! { br { key: "br-{idx}" } },
            }
        }
    }
}
