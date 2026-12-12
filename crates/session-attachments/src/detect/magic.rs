//! Binary magic-byte sniffing, GIF header bounds validation, and top-level classification.

use gatehouse_wire::{AttachmentKind, MAX_ATTACHMENT_IMAGE_DIMENSION};
use mochiba_state::ServerError;

use super::text::{classify_text, is_valid_utf8_text_prefix};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedMedia {
    pub media_type: &'static str,
    pub kind: AttachmentKind,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub is_raster_previewable: bool,
}

/// Classify an attachment from its sniffed magic bytes (up to 8 KiB) and filename extension.
pub fn classify(filename: &str, prefix: &[u8]) -> Result<DetectedMedia, ServerError> {
    if prefix.is_empty() {
        return Err(ServerError::Invalid);
    }
    let ext = filename
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();

    if let Some(detected) = sniff_binary_magic(prefix)? {
        ensure_extension_compatible(&ext, detected.media_type)?;
        return Ok(detected);
    }

    // Reject files claiming binary/media extensions when their magic bytes do not match.
    if is_strict_magic_extension(&ext) {
        return Err(ServerError::Invalid);
    }

    if is_valid_utf8_text_prefix(prefix) {
        return Ok(classify_text(&ext, filename, prefix));
    }

    Ok(plain("application/octet-stream", AttachmentKind::Binary))
}

fn sniff_binary_magic(prefix: &[u8]) -> Result<Option<DetectedMedia>, ServerError> {
    if prefix.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Ok(Some(raster("image/png")));
    }
    if prefix.starts_with(b"\xFF\xD8\xFF") {
        return Ok(Some(raster("image/jpeg")));
    }
    if prefix.len() >= 12 && &prefix[0..4] == b"RIFF" && &prefix[8..12] == b"WEBP" {
        return Ok(Some(raster("image/webp")));
    }
    if prefix.starts_with(b"GIF87a") || prefix.starts_with(b"GIF89a") {
        let (width, height) = parse_gif_dimensions(prefix)?;
        return Ok(Some(DetectedMedia {
            media_type: "image/gif",
            kind: AttachmentKind::Image,
            width: Some(width),
            height: Some(height),
            is_raster_previewable: false,
        }));
    }
    if prefix.starts_with(b"%PDF-") {
        return Ok(Some(plain("application/pdf", AttachmentKind::Pdf)));
    }
    if let Some(av) = sniff_audio_video(prefix) {
        return Ok(Some(av));
    }
    if let Some(archive) = sniff_archive(prefix) {
        return Ok(Some(archive));
    }
    Ok(None)
}

fn sniff_audio_video(prefix: &[u8]) -> Option<DetectedMedia> {
    if prefix.len() >= 12 && &prefix[0..4] == b"RIFF" && &prefix[8..12] == b"WAVE" {
        return Some(plain("audio/wav", AttachmentKind::Audio));
    }
    if prefix.starts_with(b"OggS") {
        return Some(plain("audio/ogg", AttachmentKind::Audio));
    }
    if prefix.starts_with(b"fLaC") {
        return Some(plain("audio/flac", AttachmentKind::Audio));
    }
    if prefix.starts_with(b"ID3")
        || (prefix.len() >= 2 && prefix[0] == 0xFF && matches!(prefix[1], 0xFB | 0xF3 | 0xF2))
    {
        return Some(plain("audio/mpeg", AttachmentKind::Audio));
    }
    if prefix.starts_with(b"\x1A\x45\xDF\xA3") {
        return Some(plain("video/webm", AttachmentKind::Video));
    }
    if prefix.len() >= 12 && &prefix[4..8] == b"ftyp" {
        let brand = &prefix[8..12];
        if matches!(brand, b"M4A " | b"M4B ") {
            return Some(plain("audio/mp4", AttachmentKind::Audio));
        }
        if brand == b"qt  " {
            return Some(plain("video/quicktime", AttachmentKind::Video));
        }
        if matches!(
            brand,
            b"isom" | b"iso2" | b"mp41" | b"mp42" | b"avc1" | b"M4V "
        ) {
            return Some(plain("video/mp4", AttachmentKind::Video));
        }
    }
    None
}

fn sniff_archive(prefix: &[u8]) -> Option<DetectedMedia> {
    if prefix.starts_with(b"PK\x03\x04")
        || prefix.starts_with(b"PK\x05\x06")
        || prefix.starts_with(b"PK\x07\x08")
    {
        return Some(plain("application/zip", AttachmentKind::Archive));
    }
    if prefix.starts_with(b"\x1F\x8B") {
        return Some(plain("application/gzip", AttachmentKind::Archive));
    }
    if prefix.starts_with(b"\x28\xB5\x2F\xFD") {
        return Some(plain("application/zstd", AttachmentKind::Archive));
    }
    if prefix.len() >= 262 && &prefix[257..262] == b"ustar" {
        return Some(plain("application/x-tar", AttachmentKind::Archive));
    }
    None
}

fn parse_gif_dimensions(prefix: &[u8]) -> Result<(u32, u32), ServerError> {
    if prefix.len() < 10 {
        return Err(ServerError::Invalid);
    }
    let width = u32::from(u16::from_le_bytes([prefix[6], prefix[7]]));
    let height = u32::from(u16::from_le_bytes([prefix[8], prefix[9]]));
    if !(1..=MAX_ATTACHMENT_IMAGE_DIMENSION).contains(&width)
        || !(1..=MAX_ATTACHMENT_IMAGE_DIMENSION).contains(&height)
    {
        return Err(ServerError::Invalid);
    }
    Ok((width, height))
}

fn is_strict_magic_extension(ext: &str) -> bool {
    matches!(ext, "png" | "jpg" | "jpeg" | "webp" | "gif" | "pdf")
}

fn ensure_extension_compatible(ext: &str, media_type: &str) -> Result<(), ServerError> {
    let ok = match ext {
        "png" => media_type == "image/png",
        "jpg" | "jpeg" => media_type == "image/jpeg",
        "webp" => media_type == "image/webp",
        "gif" => media_type == "image/gif",
        "pdf" => media_type == "application/pdf",
        _ => true,
    };
    if ok {
        Ok(())
    } else {
        Err(ServerError::Invalid)
    }
}

fn raster(media_type: &'static str) -> DetectedMedia {
    DetectedMedia {
        media_type,
        kind: AttachmentKind::Image,
        width: None,
        height: None,
        is_raster_previewable: true,
    }
}

pub(super) fn plain(media_type: &'static str, kind: AttachmentKind) -> DetectedMedia {
    DetectedMedia {
        media_type,
        kind,
        width: None,
        height: None,
        is_raster_previewable: false,
    }
}
