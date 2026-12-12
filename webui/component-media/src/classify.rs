//! MIME and extension classification shared across attachments and workspace file viewers.

use gatehouse_wire::AttachmentKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MediaKind {
    Image,
    Svg,
    Pdf,
    Audio,
    Video,
    Markdown,
    Html,
    Json,
    Csv,
    Code,
    #[default]
    Text,
    Archive,
    Binary,
}

impl MediaKind {
    pub const fn from_attachment_kind(kind: AttachmentKind) -> Self {
        match kind {
            AttachmentKind::Image => Self::Image,
            AttachmentKind::Svg => Self::Svg,
            AttachmentKind::Pdf => Self::Pdf,
            AttachmentKind::Audio => Self::Audio,
            AttachmentKind::Video => Self::Video,
            AttachmentKind::Markdown => Self::Markdown,
            AttachmentKind::Html => Self::Html,
            AttachmentKind::Json => Self::Json,
            AttachmentKind::Csv => Self::Csv,
            AttachmentKind::Code => Self::Code,
            AttachmentKind::Text => Self::Text,
            AttachmentKind::Archive => Self::Archive,
            AttachmentKind::Binary => Self::Binary,
        }
    }

    pub const fn to_attachment_kind(self) -> AttachmentKind {
        match self {
            Self::Image => AttachmentKind::Image,
            Self::Svg => AttachmentKind::Svg,
            Self::Pdf => AttachmentKind::Pdf,
            Self::Audio => AttachmentKind::Audio,
            Self::Video => AttachmentKind::Video,
            Self::Markdown => AttachmentKind::Markdown,
            Self::Html => AttachmentKind::Html,
            Self::Json => AttachmentKind::Json,
            Self::Csv => AttachmentKind::Csv,
            Self::Code => AttachmentKind::Code,
            Self::Text => AttachmentKind::Text,
            Self::Archive => AttachmentKind::Archive,
            Self::Binary => AttachmentKind::Binary,
        }
    }

    /// True when the file should be opened via streaming URL rather than UTF-8 text reads.
    pub const fn is_binary_stream(self) -> bool {
        matches!(
            self,
            Self::Image
                | Self::Svg
                | Self::Pdf
                | Self::Audio
                | Self::Video
                | Self::Archive
                | Self::Binary
        )
    }

    /// True when rendered safely via `<img src>`.
    pub const fn is_image_like(self) -> bool {
        matches!(self, Self::Image | Self::Svg)
    }

    /// Short uppercase badge label for compact cards and headers.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Image => "IMG",
            Self::Svg => "SVG",
            Self::Pdf => "PDF",
            Self::Audio => "AUDIO",
            Self::Video => "VIDEO",
            Self::Markdown => "MD",
            Self::Html => "HTML",
            Self::Json => "JSON",
            Self::Csv => "CSV",
            Self::Code => "CODE",
            Self::Text => "TEXT",
            Self::Archive => "ZIP",
            Self::Binary => "BIN",
        }
    }
}

/// Returns true when a basename names a Dockerfile or Containerfile variant.
fn is_dockerfile_name(base: &str) -> bool {
    base == "Dockerfile"
        || base == "Containerfile"
        || base.starts_with("Dockerfile.")
        || base.starts_with("Containerfile.")
}

/// Classifies a file using its MIME type (when present) and filename extension.
pub fn classify_media(mime: Option<&str>, filename: &str) -> MediaKind {
    let base_name = filename.rsplit('/').next().unwrap_or(filename);
    let ext = filename
        .rsplit('.')
        .next()
        .filter(|_| filename.contains('.'))
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();

    if let Some(raw_mime) = mime {
        let base = raw_mime
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        match base.as_str() {
            "image/svg+xml" => return MediaKind::Svg,
            "image/png" | "image/jpeg" | "image/webp" | "image/gif" => return MediaKind::Image,
            "application/pdf" => return MediaKind::Pdf,
            "text/html" | "application/xhtml+xml" => return MediaKind::Html,
            "text/markdown" | "text/x-markdown" => return MediaKind::Markdown,
            "application/json" | "text/json" => return MediaKind::Json,
            "text/csv" | "text/tab-separated-values" => return MediaKind::Csv,
            m if m.starts_with("audio/") => return MediaKind::Audio,
            m if m.starts_with("video/") => return MediaKind::Video,
            "application/zip" | "application/gzip" | "application/x-gzip" | "application/x-tar"
            | "application/zstd" => return MediaKind::Archive,
            _ => {}
        }
    }

    if is_dockerfile_name(base_name) {
        return MediaKind::Code;
    }

    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "gif" => MediaKind::Image,
        "svg" => MediaKind::Svg,
        "pdf" => MediaKind::Pdf,
        "mp3" | "wav" | "ogg" | "oga" | "flac" | "m4a" | "aac" | "opus" => MediaKind::Audio,
        "mp4" | "webm" | "mov" | "m4v" | "ogv" => MediaKind::Video,
        "md" | "markdown" | "mdx" => MediaKind::Markdown,
        "html" | "htm" => MediaKind::Html,
        "json" | "jsonl" | "ndjson" => MediaKind::Json,
        "csv" | "tsv" => MediaKind::Csv,
        "zip" | "gz" | "tgz" | "tar" | "zst" | "bz2" | "xz" | "7z" => MediaKind::Archive,
        "txt" | "log" | "env" => MediaKind::Text,
        other if language_for_extension(other).is_some() => MediaKind::Code,
        "" => {
            if matches!(
                base_name,
                "Makefile" | "Dockerfile" | "justfile" | "Justfile" | "LICENSE" | "README"
            ) {
                MediaKind::Code
            } else if mime.is_some_and(|m| m.starts_with("text/")) {
                MediaKind::Text
            } else {
                MediaKind::Binary
            }
        }
        _ if mime.is_some_and(|m| m.starts_with("text/")) => MediaKind::Text,
        _ => MediaKind::Binary,
    }
}

/// Maps a filename to a syntax-highlighting language tag.
pub fn language_for_filename(filename: &str) -> Option<&'static str> {
    let base = filename.rsplit('/').next().unwrap_or(filename);
    if is_dockerfile_name(base) {
        return Some("dockerfile");
    }
    if matches!(base, "justfile" | "Justfile" | "Makefile") {
        return Some("sh");
    }
    let ext = base
        .rsplit('.')
        .next()
        .filter(|_| base.contains('.'))?
        .to_ascii_lowercase();
    language_for_extension(&ext)
}

fn language_for_extension(ext: &str) -> Option<&'static str> {
    match ext {
        "rs" => Some("rust"),
        "ts" | "tsx" => Some("ts"),
        "js" | "jsx" | "mjs" | "cjs" => Some("js"),
        "py" | "pyi" => Some("python"),
        "go" => Some("go"),
        "sh" | "bash" | "zsh" => Some("sh"),
        "json" | "jsonl" => Some("json"),
        "toml" => Some("toml"),
        "yaml" | "yml" => Some("yaml"),
        "sql" => Some("sql"),
        "html" | "htm" | "xml" => Some("html"),
        "css" | "scss" => Some("css"),
        "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" => Some("cpp"),
        "diff" | "patch" => Some("diff"),
        "md" | "markdown" | "mdx" => Some("markdown"),
        "dockerfile" => Some("dockerfile"),
        "csv" | "tsv" => Some("csv"),
        _ => None,
    }
}

/// Formats byte counts cleanly for dense metadata rows.
#[allow(clippy::cast_precision_loss)]
pub fn format_bytes(bytes: u64) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * 1024;
    if bytes >= MIB {
        format!("{:.1} MiB", bytes as f64 / MIB as f64)
    } else if bytes >= KIB {
        format!("{:.1} KiB", bytes as f64 / KIB as f64)
    } else {
        format!("{bytes} B")
    }
}

/// Appends `download=1` to a same-origin media URL without duplicating query delimiters.
pub fn with_download_param(url: &str) -> String {
    if url.contains("download=1") {
        return url.to_owned();
    }
    if url.contains('?') {
        format!("{url}&download=1")
    } else {
        format!("{url}?download=1")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dockerfile_and_containerfile_variants_classify_as_code() {
        for path in [
            "Dockerfile",
            "deploy/Dockerfile.prod",
            "Containerfile",
            "Containerfile.dev",
            "app.dockerfile",
        ] {
            assert_eq!(classify_media(None, path), MediaKind::Code, "path={path}");
            assert_eq!(
                language_for_filename(path),
                Some("dockerfile"),
                "lang={path}"
            );
        }
    }
}
