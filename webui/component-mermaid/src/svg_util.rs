//! Shared XML escaping, SVG boilerplate, and Mochiba dark-mode theme helpers.

use std::fmt::Write as _;

/// Escapes XML special characters so untrusted Mermaid labels cannot inject markup.
pub(crate) fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c if c.is_control() && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

/// Truncates long labels gracefully with an ellipsis while preserving UTF-8 boundaries.
pub(crate) fn truncate_label(input: &str, max_chars: usize) -> String {
    let count = input.chars().count();
    if count <= max_chars {
        return input.to_owned();
    }
    let prefix: String = input.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{prefix}...")
}

/// Writes the SVG opening tag and Mochiba Obsidian Precision defs with namespaced marker IDs.
pub(crate) fn begin_svg(
    out: &mut String,
    width: f64,
    height: f64,
    aria_label: &str,
    id_prefix: &str,
) {
    let safe_prefix: String = id_prefix
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-'))
        .collect();
    let prefix = if safe_prefix.is_empty() {
        "m"
    } else {
        safe_prefix.as_str()
    };
    let _ = write!(
        out,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width:.1} {height:.1}" width="{width:.1}" height="{height:.1}" role="img" aria-label="{label}" class="mermaid-svg">"#,
        label = escape_xml(aria_label),
    );
    let _ = write!(
        out,
        r#"<defs>
<marker id="{prefix}-arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse">
  <path d="M 1 1.5 L 9 5 L 1 8.5 z" fill="var(--muted, #8b8b96)"/>
</marker>
<marker id="{prefix}-arrow-accent" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse">
  <path d="M 1 1.5 L 9 5 L 1 8.5 z" fill="var(--accent, #3b82f6)"/>
</marker>
<marker id="{prefix}-cross" viewBox="0 0 10 10" refX="5" refY="5" markerWidth="8" markerHeight="8" orient="auto">
  <path d="M 2 2 L 8 8 M 8 2 L 2 8" stroke="var(--danger, #f87171)" stroke-width="1.6" fill="none"/>
</marker>
</defs>"#,
    );
    let _ = write!(
        out,
        r#"<rect x="0" y="0" width="{width:.1}" height="{height:.1}" rx="6" fill="var(--panel, #09090b)"/>"#,
    );
}

pub(crate) fn end_svg(out: &mut String) {
    out.push_str("</svg>");
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn copy_text(text: &str) {
    let owned = text.to_owned();
    wasm_bindgen_futures::spawn_local(async move {
        if let Some(window) = web_sys::window() {
            let clipboard = window.navigator().clipboard();
            let _ = wasm_bindgen_futures::JsFuture::from(clipboard.write_text(&owned)).await;
        }
    });
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn copy_text(_text: &str) {}

#[cfg(target_arch = "wasm32")]
pub(crate) fn download_svg_file(svg: &str) {
    use wasm_bindgen::JsCast as _;

    let parts = js_sys::Array::new();
    parts.push(&wasm_bindgen::JsValue::from_str(svg));
    let bag = web_sys::BlobPropertyBag::new();
    bag.set_type("image/svg+xml;charset=utf-8");
    let Ok(blob) = web_sys::Blob::new_with_str_sequence_and_options(&parts, &bag) else {
        return;
    };
    let Ok(url) = web_sys::Url::create_object_url_with_blob(&blob) else {
        return;
    };
    if let Some(document) = web_sys::window().and_then(|w| w.document())
        && let Ok(el) = document.create_element("a")
        && let Ok(anchor) = el.dyn_into::<web_sys::HtmlAnchorElement>()
    {
        anchor.set_href(&url);
        anchor.set_download("diagram.svg");
        anchor.click();
    }
    let _ = web_sys::Url::revoke_object_url(&url);
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn download_svg_file(_svg: &str) {}
