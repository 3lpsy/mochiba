//! Sandboxed HTML document preview with strict outbound-blocking CSP and Preview/Source switcher.

use dioxus::prelude::*;

use crate::classify::with_download_param;

/// Strict empty sandbox attribute blocking scripts, same-origin access, forms, and popups.
pub const HTML_SANDBOX_ATTR: &str = "";

/// Strict CSP injected into `srcdoc` previews to block external images, styles, media, and frames.
pub const HTML_PREVIEW_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; img-src data:;";

/// Strips attacker-supplied `<meta>` / `<base>` tags and injects a strict CSP `<meta>` directive.
pub fn sanitize_html_srcdoc(html: &str) -> String {
    let stripped = strip_tags(html, &["meta", "base"]);
    let csp_meta =
        format!(r#"<meta http-equiv="Content-Security-Policy" content="{HTML_PREVIEW_CSP}">"#);
    if let Some(insert_at) = find_head_open_end(&stripped) {
        let mut out = String::with_capacity(stripped.len() + csp_meta.len());
        out.push_str(&stripped[..insert_at]);
        out.push_str(&csp_meta);
        out.push_str(&stripped[insert_at..]);
        out
    } else {
        format!("{csp_meta}{stripped}")
    }
}

fn find_head_open_end(html: &str) -> Option<usize> {
    let lower = html.to_ascii_lowercase();
    let mut offset = 0;
    while let Some(rel) = lower[offset..].find("<head") {
        let pos = offset + rel;
        let after = lower.as_bytes().get(pos + 5).copied();
        if matches!(after, Some(b'>' | b' ' | b'\t' | b'\n' | b'\r' | b'/'))
            && let Some(end) = find_tag_end(html, pos)
        {
            return Some(end);
        }
        offset = pos + 5;
    }
    None
}

fn strip_tags(html: &str, blocked: &[&str]) -> String {
    let mut out = String::with_capacity(html.len());
    let mut cursor = 0;
    while cursor < html.len() {
        let Some(rel) = html[cursor..].find('<') else {
            out.push_str(&html[cursor..]);
            break;
        };
        let lt = cursor + rel;
        out.push_str(&html[cursor..lt]);
        if is_blocked_tag_start(&html[lt..], blocked) {
            if let Some(end) = find_tag_end(html, lt) {
                cursor = end;
            } else {
                // Drop unterminated blocked tag rather than letting it pass through.
                break;
            }
        } else {
            out.push('<');
            cursor = lt + 1;
        }
    }
    out
}

fn is_blocked_tag_start(slice: &str, blocked: &[&str]) -> bool {
    let rest = slice.strip_prefix('<').unwrap_or("");
    let rest = rest
        .trim_start()
        .strip_prefix('/')
        .unwrap_or(rest.trim_start());
    for tag in blocked {
        if rest.len() >= tag.len()
            && rest.is_char_boundary(tag.len())
            && rest[..tag.len()].eq_ignore_ascii_case(tag)
        {
            let next = rest.as_bytes().get(tag.len()).copied();
            if matches!(
                next,
                None | Some(b'>' | b'/' | b' ' | b'\t' | b'\n' | b'\r')
            ) {
                return true;
            }
        }
    }
    false
}

fn find_tag_end(html: &str, start: usize) -> Option<usize> {
    let mut quote: Option<char> = None;
    for (rel, ch) in html[start..].char_indices() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            }
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
        } else if ch == '>' {
            return Some(start + rel + 1);
        }
    }
    None
}

/// Renders HTML content with a Preview/Source toggle; Preview uses a zero-privilege sandbox iframe.
#[component]
pub fn HtmlViewer(
    html: String,
    name: String,
    #[props(default)] download_url: Option<String>,
    #[props(default)] hide_toolbar_tabs: bool,
) -> Element {
    let mut show_source = use_signal(|| false);
    let dl = download_url.map(|u| with_download_param(&u));
    let safe_srcdoc = sanitize_html_srcdoc(&html);

    rsx! {
        div { class: "media-html-viewer",
            if !hide_toolbar_tabs {
                div { class: "media-toolbar",
                    div { class: "media-toolbar-info",
                        span { class: "media-kind-badge", "HTML" }
                        span { class: "media-filename", title: "{name}", "{name}" }
                        span { class: "media-meta", "Sandboxed" }
                    }
                    div { class: "media-toolbar-actions",
                        div { class: "media-mode-tabs", role: "tablist", aria_label: "HTML view mode",
                            button {
                                r#type: "button",
                                role: "tab",
                                aria_selected: !show_source(),
                                class: if show_source() { "" } else { "active" },
                                onclick: move |_| show_source.set(false),
                                "Preview"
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
                        if let Some(url) = dl {
                            a { class: "button", href: "{url}", download: "{name}", "Download" }
                        }
                    }
                }
            }
            if show_source() && !hide_toolbar_tabs {
                pre { class: "media-source-pre",
                    code { "{html}" }
                }
            } else {
                iframe {
                    class: "html-sandbox-frame",
                    "sandbox": HTML_SANDBOX_ATTR,
                    referrerpolicy: "no-referrer",
                    title: "{name}",
                    srcdoc: "{safe_srcdoc}",
                }
            }
        }
    }
}
