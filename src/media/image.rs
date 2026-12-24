//! Image preparation (GOWA `prepareImageForSend`, `FitThumbnail`).

use std::io::Cursor;

use image::{
    DynamicImage, GenericImageView, ImageDecoder, ImageFormat, codecs::jpeg::JpegEncoder,
    imageops::FilterType,
};

/// GOWA `ThumbnailMaxWidth` x `ThumbnailMaxHeight`.
const THUMB_MAX_W: u32 = 100;
const THUMB_MAX_H: u32 = 512;
/// GOWA `compressedImageMaxEdge` / `hdImageMaxEdge`.
const COMPRESSED_MAX_W: u32 = 600;
const HD_MAX_EDGE: u32 = 2560;
/// Refuse to decode rasters above this many pixels (decompression bombs).
const MAX_PIXELS: u64 = 64_000_000;

pub struct PreparedImage {
    pub bytes: Vec<u8>,
    pub mime: String,
    pub width: u32,
    pub height: u32,
    /// JPEG thumbnail, absent when the image could not be decoded.
    pub thumbnail: Option<Vec<u8>>,
}

/// Shrink to fit inside `max_w` x `max_h`, never enlarging.
fn fit_box(img: &DynamicImage, max_w: u32, max_h: u32) -> DynamicImage {
    let (w, h) = img.dimensions();
    if w <= max_w && h <= max_h {
        return img.clone();
    }
    img.resize(max_w, max_h, FilterType::Lanczos3)
}

fn encode(img: &DynamicImage, format: ImageFormat) -> anyhow::Result<Vec<u8>> {
    let mut out = Cursor::new(Vec::new());
    match format {
        // JPEG has no alpha channel.
        ImageFormat::Jpeg => DynamicImage::ImageRgb8(img.to_rgb8()).write_to(&mut out, format)?,
        _ => img.write_to(&mut out, format)?,
    }
    Ok(out.into_inner())
}

pub fn thumbnail(img: &DynamicImage) -> anyhow::Result<Vec<u8>> {
    encode(&fit_box(img, THUMB_MAX_W, THUMB_MAX_H), ImageFormat::Jpeg)
}

fn decode(bytes: &[u8]) -> anyhow::Result<(DynamicImage, ImageFormat)> {
    let reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let format = reader
        .format()
        .ok_or_else(|| anyhow::anyhow!("unknown image format"))?;
    let (w, h) = reader.into_dimensions()?;
    if u64::from(w) * u64::from(h) > MAX_PIXELS {
        anyhow::bail!("image too large: {w}x{h}");
    }
    Ok((image::load_from_memory_with_format(bytes, format)?, format))
}

/// Whether a send can decode this JPEG or PNG, within the pixel budget.
pub fn is_jpeg_or_png(bytes: &[u8]) -> bool {
    matches!(decode(bytes), Ok((_, ImageFormat::Jpeg | ImageFormat::Png)))
}

/// GOWA `SendImage` preparation: WebP is converted to PNG, `compress`
/// fits the image in 600x2560, `hd` caps the long edge at 2560 as JPEG.
pub fn prepare(bytes: Vec<u8>, compress: bool, hd: bool) -> anyhow::Result<PreparedImage> {
    let (img, format) = decode(&bytes)?;
    let thumbnail = Some(thumbnail(&img)?);

    let (out, out_format) = if hd {
        let fitted = fit_box(&img, HD_MAX_EDGE, HD_MAX_EDGE);
        (encode(&fitted, ImageFormat::Jpeg)?, ImageFormat::Jpeg)
    } else if compress {
        let target = if format == ImageFormat::Jpeg {
            ImageFormat::Jpeg
        } else {
            ImageFormat::Png
        };
        (
            encode(&fit_box(&img, COMPRESSED_MAX_W, HD_MAX_EDGE), target)?,
            target,
        )
    } else if format == ImageFormat::WebP {
        (encode(&img, ImageFormat::Png)?, ImageFormat::Png)
    } else {
        (bytes, format)
    };

    let (width, height) = image::ImageReader::new(Cursor::new(&out))
        .with_guessed_format()?
        .into_dimensions()?;
    Ok(PreparedImage {
        mime: out_format.to_mime_type().to_owned(),
        bytes: out,
        width,
        height,
        thumbnail,
    })
}

/// GOWA `populateInteractiveCardImage`: full size and thumbnail of a carousel card.
const CARD_MAX_EDGE: u32 = 1280;
const CARD_QUALITY: u8 = 85;
const CARD_THUMB_EDGE: u32 = 160;

/// Dimensions of a JPEG or PNG; `None` for anything else.
pub fn jpeg_or_png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    if !matches!(reader.format()?, ImageFormat::Jpeg | ImageFormat::Png) {
        return None;
    }
    reader.into_dimensions().ok()
}

/// A carousel card image: EXIF-rotated, fitted in 1280x1280, transparency on
/// white, as JPEG, plus a 160x160 center-cropped thumbnail.
pub fn carousel_card(bytes: &[u8]) -> anyhow::Result<PreparedImage> {
    let mut decoder = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()?
        .into_decoder()?;
    let orientation = decoder.orientation()?;
    let mut img = DynamicImage::from_decoder(decoder)?;
    img.apply_orientation(orientation);
    let full = on_white(&fit_box(&img, CARD_MAX_EDGE, CARD_MAX_EDGE));
    let thumb =
        on_white(&img.resize_to_fill(CARD_THUMB_EDGE, CARD_THUMB_EDGE, FilterType::Lanczos3));
    let mut out = Vec::new();
    full.write_with_encoder(JpegEncoder::new_with_quality(&mut out, CARD_QUALITY))?;
    Ok(PreparedImage {
        bytes: out,
        mime: ImageFormat::Jpeg.to_mime_type().to_owned(),
        width: full.width(),
        height: full.height(),
        thumbnail: Some(encode(&thumb, ImageFormat::Jpeg)?),
    })
}

/// Composite transparency onto white, since JPEG has no alpha channel.
fn on_white(img: &DynamicImage) -> DynamicImage {
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    DynamicImage::ImageRgb8(image::RgbImage::from_fn(w, h, |x, y| {
        let [r, g, b, a] = rgba.get_pixel(x, y).0.map(u16::from);
        image::Rgb([r, g, b].map(|c| ((c * a + 255 * (255 - a)) / 255) as u8))
    }))
}

/// GOWA `MaxGroupPhotoDimension` / `GroupPhotoQuality`.
const GROUP_PHOTO_EDGE: u32 = 640;
const GROUP_PHOTO_QUALITY: u8 = 80;
/// GOWA `ValidateGroupPhotoFormat` input cap.
const GROUP_PHOTO_MAX_INPUT: usize = 10 * 1024 * 1024;

/// GOWA `ValidateGroupPhotoFormat`: declared type, size, and sniffed format.
/// The error text is what GOWA puts after `Image validation failed: `.
pub fn validate_group_photo(content_type: &str, bytes: &[u8]) -> Result<(), String> {
    if !content_type.is_empty()
        && !matches!(
            content_type,
            "image/jpeg" | "image/jpg" | "image/png" | "image/webp"
        )
    {
        return Err(format!(
            "unsupported image format: {content_type} (supported: JPEG, PNG, WebP)"
        ));
    }
    if bytes.len() > GROUP_PHOTO_MAX_INPUT {
        return Err(format!(
            "image file too large: {} bytes (max 10MB for processing)",
            bytes.len()
        ));
    }
    let reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| format!("invalid image file: {e}"))?;
    let format = reader
        .format()
        .ok_or_else(|| "invalid image file: image: unknown format".to_owned())?;
    let (w, h) = reader
        .into_dimensions()
        .map_err(|e| format!("invalid image file: {e}"))?;
    if u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err(format!("invalid image file: image too large: {w}x{h}"));
    }
    if !matches!(
        format,
        ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP
    ) {
        return Err(format!(
            "unsupported image format detected: {}",
            format
                .extensions_str()
                .first()
                .copied()
                .unwrap_or("unknown")
        ));
    }
    Ok(())
}

/// GOWA `ProcessGroupPhoto`: centre-crop to a square, shrink to 640px,
/// re-encode as JPEG (quality 80).
pub fn group_photo(bytes: &[u8]) -> anyhow::Result<Vec<u8>> {
    let (img, _) = decode(bytes)?;
    let (w, h) = img.dimensions();
    let side = w.min(h);
    let square = img.crop_imm((w - side) / 2, (h - side) / 2, side, side);
    let square = if side > GROUP_PHOTO_EDGE {
        square.resize_exact(GROUP_PHOTO_EDGE, GROUP_PHOTO_EDGE, FilterType::Lanczos3)
    } else {
        square
    };
    let mut out = Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, GROUP_PHOTO_QUALITY)
        .encode_image(&DynamicImage::ImageRgb8(square.to_rgb8()))?;
    Ok(out.into_inner())
}

/// Best-effort JPEG thumbnail of arbitrary image bytes (documents, links).
pub fn thumbnail_of(bytes: &[u8]) -> Option<Vec<u8>> {
    decode(bytes).ok().and_then(|(img, _)| thumbnail(&img).ok())
}

/// GOWA `stickerMaxEdge`.
pub const STICKER_EDGE: u32 = 512;

/// `(animated, width, height)` of a WebP container, read from its header
/// (GOWA `getWebPInfo`, which shells out to `webpmux -info`).
pub fn webp_info(bytes: &[u8]) -> Option<(bool, u32, u32)> {
    if bytes.len() < 30 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return None;
    }
    let le24 = |b: &[u8]| u32::from(b[0]) | u32::from(b[1]) << 8 | u32::from(b[2]) << 16;
    match &bytes[12..16] {
        // Extended format: flags byte (bit 1 = animation), canvas size - 1.
        b"VP8X" => Some((
            bytes[20] & 0x02 != 0,
            le24(&bytes[24..27]) + 1,
            le24(&bytes[27..30]) + 1,
        )),
        // Lossless: signature 0x2f, then 14-bit width-1 / height-1.
        b"VP8L" if bytes[20] == 0x2f => {
            let bits = u32::from_le_bytes([bytes[21], bytes[22], bytes[23], bytes[24]]);
            Some((false, (bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1))
        }
        // Lossy: 3 byte frame tag, start code 9d 01 2a, 14-bit sizes.
        b"VP8 " if bytes[23..26] == [0x9d, 0x01, 0x2a] => Some((
            false,
            u32::from(u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3fff),
            u32::from(u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3fff),
        )),
        _ => None,
    }
}

/// Decode (first frame of a GIF), fit inside 512x512 and return the PNG that
/// is then converted to WebP, with the fitted size.
pub fn sticker_png(bytes: &[u8]) -> anyhow::Result<(Vec<u8>, u32, u32)> {
    let (img, _) = decode(bytes)?;
    let fitted = fit_box(&img, STICKER_EDGE, STICKER_EDGE);
    let (w, h) = fitted.dimensions();
    Ok((encode(&fitted, ImageFormat::Png)?, w, h))
}

/// Lossless WebP without ffmpeg (larger than GOWA's lossy q60 output).
pub fn png_to_webp_lossless(png: &[u8]) -> anyhow::Result<Vec<u8>> {
    let img = image::load_from_memory_with_format(png, ImageFormat::Png)?;
    encode(&img, ImageFormat::WebP)
}

#[cfg(test)]
pub(crate) fn sample_png(w: u32, h: u32) -> Vec<u8> {
    let img = DynamicImage::new_rgba8(w, h);
    encode(&img, ImageFormat::Png).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compress_fits_width() {
        let p = prepare(sample_png(1200, 800), true, false).unwrap();
        assert_eq!((p.width, p.height), (600, 400));
        assert_eq!(p.mime, "image/png");
        let thumb = image::load_from_memory(&p.thumbnail.unwrap()).unwrap();
        assert_eq!(thumb.width(), 100);
    }

    #[test]
    fn carousel_card_is_a_fitted_opaque_jpeg() {
        let p = carousel_card(&sample_png(1600, 800)).unwrap();
        assert_eq!((p.width, p.height), (1280, 640));
        let thumb = p.thumbnail.unwrap();
        assert_eq!(jpeg_or_png_size(&thumb), Some((160, 160)));
        for bytes in [&p.bytes, &thumb] {
            assert_eq!(image::guess_format(bytes).unwrap(), ImageFormat::Jpeg);
            // The transparent sample turns white, not black.
            let px = image::load_from_memory(bytes).unwrap().get_pixel(0, 0);
            assert!(px.0[..3].iter().all(|c| *c > 250), "{px:?}");
        }
        // Small images keep their size.
        let small = carousel_card(&sample_png(40, 20)).unwrap();
        assert_eq!((small.width, small.height), (40, 20));
        assert!(carousel_card(b"nope").is_err());
    }

    #[test]
    fn carousel_card_honours_exif_orientation() {
        let jpeg = encode(&DynamicImage::new_rgb8(80, 40), ImageFormat::Jpeg).unwrap();
        // APP1: little-endian TIFF with Orientation=6 (rotate 90 degrees).
        let mut exif = b"Exif\0\0II*\0\x08\0\0\0\x01\0".to_vec();
        exif.extend([0x12, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0]);
        let mut rotated = jpeg[..2].to_vec();
        rotated.extend([0xff, 0xe1, 0, exif.len() as u8 + 2]);
        rotated.extend(exif);
        rotated.extend(&jpeg[2..]);
        let p = carousel_card(&rotated).unwrap();
        assert_eq!((p.width, p.height), (40, 80));
    }

    #[test]
    fn hd_is_jpeg_capped() {
        let p = prepare(sample_png(3000, 1000), false, true).unwrap();
        assert_eq!(p.mime, "image/jpeg");
        assert_eq!(p.width, 2560);
    }

    #[test]
    fn untouched_when_not_compressed() {
        let png = sample_png(50, 40);
        let p = prepare(png.clone(), false, false).unwrap();
        assert_eq!(p.bytes, png);
        assert_eq!((p.width, p.height), (50, 40));
    }

    #[test]
    fn group_photo_is_a_capped_square_jpeg() {
        let jpeg = group_photo(&sample_png(1600, 900)).unwrap();
        let img = image::load_from_memory(&jpeg).unwrap();
        assert_eq!((img.width(), img.height()), (640, 640));
        assert_eq!(
            image::guess_format(&jpeg).unwrap(),
            image::ImageFormat::Jpeg
        );
        let small = image::load_from_memory(&group_photo(&sample_png(100, 60)).unwrap()).unwrap();
        assert_eq!((small.width(), small.height()), (60, 60));
    }

    #[test]
    fn group_photo_validation_messages() {
        let png = sample_png(8, 8);
        assert!(validate_group_photo("image/png", &png).is_ok());
        assert!(validate_group_photo("", &png).is_ok());
        assert_eq!(
            validate_group_photo("image/gif", &png).unwrap_err(),
            "unsupported image format: image/gif (supported: JPEG, PNG, WebP)"
        );
        assert!(
            validate_group_photo("image/png", b"nope")
                .unwrap_err()
                .starts_with("invalid image file")
        );
        let big = vec![0u8; 10 * 1024 * 1024 + 1];
        assert_eq!(
            validate_group_photo("image/png", &big).unwrap_err(),
            "image file too large: 10485761 bytes (max 10MB for processing)"
        );
    }

    #[test]
    fn garbage_is_an_error() {
        assert!(prepare(b"not an image".to_vec(), true, false).is_err());
    }
    #[test]
    fn webp_header_info() {
        // Static: our own lossless encoder output.
        let png = sample_png(40, 30);
        let webp = png_to_webp_lossless(&png).unwrap();
        assert_eq!(webp_info(&webp), Some((false, 40, 30)));

        // Extended header with the animation flag, canvas 512x512.
        let mut anim = Vec::new();
        anim.extend_from_slice(b"RIFF\x00\x00\x00\x00WEBPVP8X\x0a\x00\x00\x00");
        anim.extend_from_slice(&[0x02, 0, 0, 0, 0xff, 0x01, 0, 0xff, 0x01, 0]);
        assert_eq!(webp_info(&anim), Some((true, 512, 512)));

        assert_eq!(webp_info(b"not a webp file at all, definitely"), None);
        assert_eq!(webp_info(&png), None);
    }

    #[test]
    fn sticker_png_fits_512() {
        let (png, w, h) = sticker_png(&sample_png(1024, 256)).unwrap();
        assert_eq!((w, h), (512, 128));
        assert!(!png.is_empty());
        let (_, w, h) = sticker_png(&sample_png(100, 80)).unwrap();
        assert_eq!((w, h), (100, 80));
    }
}
