/// Per-type security headers shared across attachment and workspace content downloads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentHeaders {
    pub content_type: String,
    pub content_disposition: String,
    pub content_security_policy: &'static str,
}

const CSP_SANDBOX: &str = "default-src 'none'; sandbox";
// Verified PDFs omit `sandbox` so Chromium PDFium and Firefox PDF.js render inline in iframes.
const CSP_INLINE_PDF: &str = "default-src 'none'; object-src 'self'; frame-ancestors 'self'";

/// Build safe `Content-Type`, RFC 5987 `Content-Disposition`, and per-type CSP headers.
pub fn content_headers(media_type: &str, filename: &str, force_download: bool) -> ContentHeaders {
    let is_pdf = media_type == "application/pdf";
    let is_safe_inline = matches!(
        media_type,
        "image/png"
            | "image/jpeg"
            | "image/webp"
            | "image/gif"
            | "text/plain"
            | "text/markdown"
            | "text/csv"
            | "text/tab-separated-values"
            | "application/json"
    ) || media_type.starts_with("audio/")
        || media_type.starts_with("video/");

    let (disposition_kind, csp) = if force_download {
        ("attachment", CSP_SANDBOX)
    } else if is_pdf {
        ("inline", CSP_INLINE_PDF)
    } else if is_safe_inline {
        ("inline", CSP_SANDBOX)
    } else {
        // Active/untrusted types (text/html, image/svg+xml, archives, binaries) force download.
        ("attachment", CSP_SANDBOX)
    };

    let ascii_fallback = ascii_filename(filename);
    let encoded_utf8 = percent_encode_rfc5987(filename);
    let content_disposition = format!(
        "{disposition_kind}; filename=\"{ascii_fallback}\"; filename*=UTF-8''{encoded_utf8}"
    );

    ContentHeaders {
        content_type: media_type.to_owned(),
        content_disposition,
        content_security_policy: csp,
    }
}

fn ascii_filename(name: &str) -> String {
    let mut out = String::with_capacity(name.len().min(128));
    for ch in name.chars() {
        if out.len() >= 120 {
            break;
        }
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_' | ' ') {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim();
    if trimmed.is_empty() {
        "attachment".into()
    } else {
        trimmed.to_owned()
    }
}

fn percent_encode_rfc5987(name: &str) -> String {
    let mut out = String::with_capacity(name.len() * 2);
    for byte in name.as_bytes() {
        let is_attr_char = byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'!' | b'#' | b'$' | b'&' | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~'
            );
        if is_attr_char {
            out.push(*byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "%{byte:02X}");
        }
    }
    out
}
