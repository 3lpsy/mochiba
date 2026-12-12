//! RFC-4180 CSV/TSV parser and paginated table viewer with sticky headers.

use dioxus::prelude::*;

pub const CSV_PAGE_SIZE: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsvTable {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub column_count: usize,
}

/// Parses RFC-4180 CSV or TSV text handling quoted fields, escaped quotes, and embedded newlines.
pub fn parse_delimited(input: &str, delimiter: char) -> CsvTable {
    let mut all_rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut chars = input.chars().peekable();
    let mut in_quotes = false;

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
            continue;
        }
        match ch {
            '"' if field.is_empty() => in_quotes = true,
            c if c == delimiter => {
                row.push(std::mem::take(&mut field));
            }
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                row.push(std::mem::take(&mut field));
                all_rows.push(std::mem::take(&mut row));
            }
            '\n' => {
                row.push(std::mem::take(&mut field));
                all_rows.push(std::mem::take(&mut row));
            }
            other => field.push(other),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        all_rows.push(row);
    }
    while all_rows
        .last()
        .is_some_and(|r| r.len() == 1 && r[0].is_empty())
    {
        all_rows.pop();
    }

    let column_count = all_rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut iter = all_rows.into_iter();
    let headers = iter.next().unwrap_or_default();
    let rows: Vec<Vec<String>> = iter.collect();
    CsvTable {
        headers,
        rows,
        column_count,
    }
}

/// Renders CSV or TSV data as a paginated sticky-header table with a Table/Source switcher.
#[component]
pub fn CsvViewer(text: String, name: String, #[props(default)] hide_mode_tabs: bool) -> Element {
    let mut show_source = use_signal(|| false);
    let mut visible_rows = use_signal(|| CSV_PAGE_SIZE);
    let is_tsv = name.to_ascii_lowercase().ends_with(".tsv");
    let table = parse_delimited(&text, if is_tsv { '\t' } else { ',' });
    let total_rows = table.rows.len();
    let limit = visible_rows().min(total_rows);

    rsx! {
        div { class: "media-csv-viewer",
            div { class: "media-toolbar",
                div { class: "media-toolbar-info",
                    span { class: "media-kind-badge", if is_tsv { "TSV" } else { "CSV" } }
                    span { class: "media-filename", title: "{name}", "{name}" }
                    span { class: "media-meta", "{total_rows} rows · {table.column_count} cols" }
                }
                if !hide_mode_tabs {
                    div { class: "media-mode-tabs", role: "tablist", aria_label: "Table view mode",
                        button {
                            r#type: "button",
                            role: "tab",
                            aria_selected: !show_source(),
                            class: if show_source() { "" } else { "active" },
                            onclick: move |_| show_source.set(false),
                            "Table"
                        }
                        button {
                            r#type: "button",
                            role: "tab",
                            aria_selected: show_source(),
                            class: if show_source() { "active" } else { "" },
                            onclick: move |_| show_source.set(true),
                            "Source"
                        }
                    }
                }
            }
            if show_source() && !hide_mode_tabs {
                pre { class: "media-source-pre", code { "{text}" } }
            } else {
                div { class: "csv-table-wrap",
                    table { class: "csv-table",
                        thead {
                            tr {
                                th { class: "csv-row-num", "#" }
                                for col_idx in 0..table.column_count {
                                    th {
                                        {table.headers.get(col_idx).map_or("", String::as_str)}
                                    }
                                }
                            }
                        }
                        tbody {
                            for (row_idx, row) in table.rows.iter().take(limit).enumerate() {
                                tr { key: "{row_idx}",
                                    td { class: "csv-row-num", "{row_idx + 1}" }
                                    for col_idx in 0..table.column_count {
                                        td {
                                            {row.get(col_idx).map_or("", String::as_str)}
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if limit < total_rows {
                    div { class: "csv-more-bar",
                        span { class: "muted", "Showing {limit} of {total_rows} rows." }
                        button {
                            r#type: "button",
                            onclick: move |_| visible_rows.set(visible_rows().saturating_add(CSV_PAGE_SIZE)),
                            "Load more"
                        }
                    }
                }
            }
        }
    }
}
