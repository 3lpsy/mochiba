use crate::markdown::ast::{
    MAX_MARKDOWN_DEPTH, MdBlock, MdInline, is_safe_link_url, parse_markdown,
};
use crate::markdown::math::latex_to_mathml;
use crate::syntax::tokens_for_language;

#[test]
fn markdown_keeps_code_and_formatting_without_executing_provider_content() {
    let blocks = parse_markdown(
        "**answer**\n\n```rust\nfn main() {}\n```\n\n<script>alert(1)</script>\n\n[bad](javascript:alert%281%29)\n\n![remote](https://example.com/track.png)",
    );
    assert!(matches!(
        &blocks[0],
        MdBlock::Paragraph(inlines)
            if matches!(&inlines[0], MdInline::Strong(inner) if inner == &[MdInline::Text("answer".into())])
    ));
    assert!(matches!(
        &blocks[1],
        MdBlock::CodeBlock { language, code } if language == "rust" && code.contains("fn main()")
    ));
    // Raw HTML becomes literal Text, never executable HTML.
    let serialized = format!("{blocks:?}");
    assert!(serialized.contains("<script>alert(1)</script>"));
    // Untrusted link and remote image never produce MdInline::Link.
    assert!(!serialized.contains("Link {"));
}

#[test]
fn links_and_inline_html_cannot_load_or_execute_untrusted_content() {
    let blocks = parse_markdown(
        r#"<img src=x onerror=alert(1)> [bad](jav&#x61;script:alert(1)) [relative](//example.com) [svg](data:image/svg+xml,x) [web](https://example.com "safe") [mail](mailto:ops@example.com)"#,
    );
    let MdBlock::Paragraph(inlines) = &blocks[0] else {
        panic!("expected paragraph");
    };
    let links: Vec<&str> = inlines
        .iter()
        .filter_map(|node| match node {
            MdInline::Link { url, .. } => Some(url.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(links, vec!["https://example.com", "mailto:ops@example.com"]);
    assert!(!is_safe_link_url("javascript:alert(1)"));
    assert!(!is_safe_link_url("//example.com"));
    assert!(!is_safe_link_url("data:image/svg+xml,x"));
    assert!(is_safe_link_url("https://example.com"));
    assert!(is_safe_link_url("mailto:user@example.com"));
}

#[test]
fn parses_gfm_tables_tasklists_mermaid_and_math() {
    let input = concat!(
        "| Crate | Status |\n",
        "| --- | --- |\n",
        "| `ui` | Ready |\n\n",
        "- [x] Done\n",
        "- [ ] Todo\n\n",
        "```mermaid\nflowchart TD\n  A --> B\n```\n\n",
        "Inline $E=mc^2$ and display:\n\n",
        "$$\n\\frac{a}{b} + \\sqrt{x}\n$$\n"
    );
    let blocks = parse_markdown(input);
    assert!(blocks.iter().any(
        |b| matches!(b, MdBlock::Table { headers, rows } if headers.len() == 2 && rows.len() == 1)
    ));
    assert!(blocks.iter().any(|b| matches!(b, MdBlock::List { items, .. } if items.len() == 2 && items[0].checked == Some(true) && items[1].checked == Some(false))));
    assert!(
        blocks.iter().any(
            |b| matches!(b, MdBlock::MermaidBlock { source } if source.contains("flowchart TD"))
        )
    );
    assert!(
        blocks
            .iter()
            .any(|b| matches!(b, MdBlock::DisplayMath(expr) if expr.contains("\\frac")))
    );

    let inline_mathml = latex_to_mathml("E=mc^2", false).expect("inline mathml");
    assert!(inline_mathml.contains("<msup><mi>c</mi><mn>2</mn></msup>"));
    assert!(!inline_mathml.contains("<script"));

    let display_mathml =
        latex_to_mathml(r"\frac{a}{b} + \sqrt{x} + \alpha", true).expect("display mathml");
    assert!(display_mathml.contains(r#"display="block""#));
    assert!(display_mathml.contains("<mfrac>"));
    assert!(display_mathml.contains("<msqrt>"));
    assert!(display_mathml.contains('\u{03b1}'));

    // Bounds check for deeply nested or oversized LaTeX.
    let huge = "x+".repeat(2_000);
    assert!(latex_to_mathml(&huge, false).is_none());
    let deep = "{".repeat(30) + "x" + &"}".repeat(30);
    assert!(latex_to_mathml(&deep, false).is_none());
}

#[test]
fn language_aware_highlighter_handles_rust_sql_and_diff() {
    let rust = tokens_for_language("rust", "pub struct Session { id: u64 } // ok");
    assert!(
        rust.iter()
            .any(|(c, t)| *c == "syntax-keyword" && t == "pub")
    );
    assert!(
        rust.iter()
            .any(|(c, t)| *c == "syntax-type" && t == "Session")
    );
    assert!(rust.iter().any(|(c, _)| *c == "syntax-comment"));

    let sql = tokens_for_language("sql", "SELECT id FROM sessions -- active");
    assert!(
        sql.iter()
            .any(|(c, t)| *c == "syntax-keyword" && t == "SELECT")
    );
    assert!(sql.iter().any(|(c, _)| *c == "syntax-comment"));

    let diff_add = tokens_for_language("diff", "+added line");
    assert_eq!(diff_add, vec![("syntax-diff-add", "+added line".into())]);
    let diff_del = tokens_for_language("diff", "-removed line");
    assert_eq!(diff_del, vec![("syntax-diff-del", "-removed line".into())]);
}

#[test]
fn deeply_nested_markdown_is_bounded_without_stack_overflow() {
    fn max_block_depth(blocks: &[MdBlock]) -> usize {
        blocks
            .iter()
            .map(|b| match b {
                MdBlock::BlockQuote(inner) => 1 + max_block_depth(inner),
                MdBlock::List { items, .. } => {
                    1 + items
                        .iter()
                        .map(|item| max_block_depth(&item.blocks))
                        .max()
                        .unwrap_or(0)
                }
                _ => 1,
            })
            .max()
            .unwrap_or(0)
    }

    let deep_quotes = format!("{}leaf text", "> ".repeat(120));
    let quote_blocks = parse_markdown(&deep_quotes);
    assert!(max_block_depth(&quote_blocks) <= MAX_MARKDOWN_DEPTH + 2);
    assert!(format!("{quote_blocks:?}").contains("leaf text"));

    let mut deep_list = String::new();
    for level in 0..80 {
        deep_list.push_str(&"  ".repeat(level));
        deep_list.push_str("- item\n");
    }
    let list_blocks = parse_markdown(&deep_list);
    assert!(max_block_depth(&list_blocks) <= MAX_MARKDOWN_DEPTH + 2);

    let deep_emphasis = format!("{}inner{}", "*".repeat(120), "*".repeat(120));
    let emph_blocks = parse_markdown(&deep_emphasis);
    assert!(format!("{emph_blocks:?}").contains("inner"));
}
