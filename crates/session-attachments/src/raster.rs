use gatehouse_wire::{MAX_ATTACHMENT_IMAGE_DIMENSION, MAX_ATTACHMENT_PREVIEW_BYTES};
use image::{
    DynamicImage, ImageFormat, ImageReader, Limits, codecs::jpeg::JpegEncoder, imageops::FilterType,
};
use mochiba_state::ServerError;
use std::path::Path;

const MAX_DECODE_ALLOC_BYTES: u64 = 128 * 1024 * 1024;
const PREVIEW_DIMENSIONS: [u32; 4] = [1600, 1200, 800, 512];
const PREVIEW_QUALITIES: [u8; 4] = [82, 70, 58, 45];

pub(crate) struct RasterInspection {
    pub width: u32,
    pub height: u32,
    pub preview: Option<(Vec<u8>, &'static str)>,
}

/// Validate a staged PNG/JPEG/WebP under strict decode limits and build a <=160 KiB preview when needed.
pub(crate) fn inspect_and_preview(
    path: &Path,
    expected_media_type: &str,
    byte_size: u64,
) -> Result<RasterInspection, ServerError> {
    let expected_format = match expected_media_type {
        "image/png" => ImageFormat::Png,
        "image/jpeg" => ImageFormat::Jpeg,
        "image/webp" => ImageFormat::WebP,
        _ => return Err(ServerError::Invalid),
    };
    let mut reader = ImageReader::open(path)
        .map_err(|_| ServerError::Unavailable)?
        .with_guessed_format()
        .map_err(|_| ServerError::Invalid)?;
    if reader.format() != Some(expected_format) {
        return Err(ServerError::Invalid);
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_ATTACHMENT_IMAGE_DIMENSION);
    limits.max_image_height = Some(MAX_ATTACHMENT_IMAGE_DIMENSION);
    limits.max_alloc = Some(MAX_DECODE_ALLOC_BYTES);
    reader.limits(limits);

    let decoded = reader.decode().map_err(|_| ServerError::Invalid)?;
    let width = decoded.width();
    let height = decoded.height();
    if width == 0
        || height == 0
        || width > MAX_ATTACHMENT_IMAGE_DIMENSION
        || height > MAX_ATTACHMENT_IMAGE_DIMENSION
    {
        return Err(ServerError::Invalid);
    }

    let preview = if byte_size <= MAX_ATTACHMENT_PREVIEW_BYTES as u64 {
        None
    } else {
        Some((encode_bounded_jpeg(&decoded)?, "image/jpeg"))
    };

    Ok(RasterInspection {
        width,
        height,
        preview,
    })
}

fn encode_bounded_jpeg(image: &DynamicImage) -> Result<Vec<u8>, ServerError> {
    for max_edge in PREVIEW_DIMENSIONS {
        let resized = if image.width() > max_edge || image.height() > max_edge {
            image.resize(max_edge, max_edge, FilterType::Triangle)
        } else {
            image.clone()
        };
        let rgb = resized.to_rgb8();
        for quality in PREVIEW_QUALITIES {
            let mut buf = Vec::new();
            let mut encoder = JpegEncoder::new_with_quality(&mut buf, quality);
            encoder
                .encode_image(&rgb)
                .map_err(|_| ServerError::Unavailable)?;
            if buf.len() <= MAX_ATTACHMENT_PREVIEW_BYTES {
                return Ok(buf);
            }
        }
    }
    Err(ServerError::Invalid)
}
