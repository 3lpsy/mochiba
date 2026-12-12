#![allow(non_snake_case)]

mod av;
mod binary;
mod classify;
mod csv;
mod html;
mod image;
mod json;
mod json_tree;
mod pdf;

pub use av::{AudioViewer, VideoViewer};
pub use binary::BinaryFileCard;
pub use classify::{
    MediaKind, classify_media, format_bytes, language_for_filename, with_download_param,
};
pub use csv::{CSV_PAGE_SIZE, CsvTable, CsvViewer, parse_delimited};
pub use html::{HTML_PREVIEW_CSP, HTML_SANDBOX_ATTR, HtmlViewer, sanitize_html_srcdoc};
pub use image::ImageViewer;
pub use json::{DEFAULT_JSON_NODE_BUDGET, JsonNodeSummary, JsonViewer, count_json_nodes};
pub use pdf::PdfViewer;

#[cfg(test)]
mod tests;
