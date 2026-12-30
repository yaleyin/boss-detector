//! Image helpers (decode with EXIF orientation, resize, grayscale conversion, blur score, JPEG encode).
//! No OpenCV; only the pure-Rust `image` and `fast_image_resize` crates.

use crate::error::{CoreError, Result};
use fast_image_resize::images::Image;
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder};

/// Decode JPG/PNG/BMP/WebP bytes, apply the EXIF orientation, and return `(width, height, rgb8)`.
pub fn decode_photo_rgb(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| CoreError::InvalidPhoto { detail: format!("cannot inspect image: {e}") })?;
    let format = reader.format();
    match format {
        Some(image::ImageFormat::Jpeg)
        | Some(image::ImageFormat::Png)
        | Some(image::ImageFormat::Bmp)
        | Some(image::ImageFormat::WebP) => {}
        other => {
            return Err(CoreError::InvalidPhoto {
                detail: format!("unsupported image format {other:?} (supported: JPG, PNG, BMP, WebP)"),
            })
        }
    }
    let mut decoder = reader
        .into_decoder()
        .map_err(|e| CoreError::InvalidPhoto { detail: format!("cannot decode image: {e}") })?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder)
        .map_err(|e| CoreError::InvalidPhoto { detail: format!("cannot decode image: {e}") })?;
    img.apply_orientation(orientation);
    let rgb = img.to_rgb8();
    let (w, h) = (rgb.width(), rgb.height());
    if w == 0 || h == 0 {
        return Err(CoreError::InvalidPhoto { detail: "image has zero dimensions".into() });
    }
    Ok((w, h, rgb.into_raw()))
}

/// Resize RGB8 (`w` x `h`) into an RGB8 (`out_w` x `out_h`) buffer with bilinear filtering.
pub fn resize_rgb_to(rgb: &[u8], w: u32, h: u32, out_w: u32, out_h: u32) -> Result<Vec<u8>> {
    if w == out_w && h == out_h {
        return Ok(rgb.to_vec());
    }
    let src = Image::from_vec_u8(w, h, rgb.to_vec(), PixelType::U8x3)
        .map_err(|e| CoreError::InvalidPhoto { detail: format!("resize source: {e}") })?;
    let mut dst = Image::new(out_w, out_h, PixelType::U8x3);
    let mut resizer = Resizer::new();
    let opts = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::Bilinear));
    resizer
        .resize(&src, &mut dst, &opts)
        .map_err(|e| CoreError::InvalidPhoto { detail: format!("resize: {e}") })?;
    Ok(dst.into_vec())
}

/// RGB8 -> 320x180 grayscale (BT.601 luma approximation: (77 R + 150 G + 29 B) / 256).
pub fn gray_320x180(rgb: &[u8], w: u32, h: u32) -> Result<Vec<u8>> {
    let small = if w == 320 && h == 180 { rgb.to_vec() } else { resize_rgb_to(rgb, w, h, 320, 180)? };
    let mut gray = Vec::with_capacity(320 * 180);
    for px in small.chunks_exact(3) {
        let y = (77 * px[0] as u32 + 150 * px[1] as u32 + 29 * px[2] as u32) >> 8;
        gray.push(y as u8);
    }
    Ok(gray)
}

/// Mean absolute difference and changed-pixel ratio between two equal-length gray buffers.
pub fn diff_stats(a: &[u8], b: &[u8], pixel_thresh: u32) -> (f64, f64) {
    debug_assert_eq!(a.len(), b.len());
    let mut sum = 0u64;
    let mut changed = 0u64;
    for (x, y) in a.iter().zip(b.iter()) {
        let d = (*x as i32 - *y as i32).unsigned_abs();
        sum += d as u64;
        if d > pixel_thresh {
            changed += 1;
        }
    }
    let n = a.len().max(1) as f64;
    (sum as f64 / n, changed as f64 / n)
}

/// Variance of the Laplacian of an RGB image's luma, used as a sharpness heuristic.
/// Higher = sharper. Computed on the aligned 112x112 face image.
pub fn laplacian_variance_rgb(rgb: &[u8], w: u32, h: u32) -> f32 {
    let w = w as usize;
    let h = h as usize;
    if w < 3 || h < 3 || rgb.len() < w * h * 3 {
        return 0.0;
    }
    let luma = |x: usize, y: usize| -> f32 {
        let o = (y * w + x) * 3;
        0.299 * rgb[o] as f32 + 0.587 * rgb[o + 1] as f32 + 0.114 * rgb[o + 2] as f32
    };
    let mut sum = 0f32;
    let mut sum_sq = 0f32;
    let mut n = 0f32;
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let lap = luma(x - 1, y) + luma(x + 1, y) + luma(x, y - 1) + luma(x, y + 1) - 4.0 * luma(x, y);
            sum += lap;
            sum_sq += lap * lap;
            n += 1.0;
        }
    }
    let mean = sum / n.max(1.0);
    (sum_sq / n.max(1.0) - mean * mean).max(0.0)
}

/// Encode an RGB8 image as JPEG with the given quality (used for the 112x112 profile thumbnail).
pub fn encode_jpeg_rgb(rgb: &[u8], w: u32, h: u32, quality: u8) -> Result<Vec<u8>> {
    let mut buf: Vec<u8> = Vec::new();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, quality);
    enc.encode(rgb, w, h, image::ExtendedColorType::Rgb8)
        .map_err(|e| CoreError::InvalidPhoto { detail: format!("jpeg encode: {e}") })?;
    Ok(buf)
}

/// Decode a JPEG buffer into RGB8.
pub fn decode_jpeg_rgb(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    let img = image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg)
        .map_err(|e| CoreError::InvalidPhoto { detail: format!("decode jpeg: {e}") })?;
    let rgb = img.to_rgb8();
    Ok((rgb.width(), rgb.height(), rgb.into_raw()))
}

/// Nearest-rank percentile on a sorted slice (clamped to the last element).
pub fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    let idx = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::codecs::jpeg::JpegEncoder;

    fn solid_png(value: u8) -> Vec<u8> {
        let img = image::RgbImage::from_pixel(64, 48, image::Rgb([value, value / 2, 255 - value]));
        let mut out = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn decodes_png_bmp_webp_jpeg() {
        let png = solid_png(90);
        let (w, h, rgb) = decode_photo_rgb(&png).unwrap();
        assert_eq!((w, h), (64, 48));
        assert_eq!(rgb.len(), 64 * 48 * 3);

        // BMP
        let img = image::RgbImage::from_pixel(32, 24, image::Rgb([10, 20, 30]));
        let mut bmp = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut std::io::Cursor::new(&mut bmp), image::ImageFormat::Bmp)
            .unwrap();
        let (w, h, _) = decode_photo_rgb(&bmp).unwrap();
        assert_eq!((w, h), (32, 24));

        // WebP (lossless via the image crate's webp encoder)
        let img = image::RgbImage::from_pixel(32, 24, image::Rgb([200, 100, 50]));
        let mut webp = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut std::io::Cursor::new(&mut webp), image::ImageFormat::WebP)
            .unwrap();
        let (w, h, _) = decode_photo_rgb(&webp).unwrap();
        assert_eq!((w, h), (32, 24));

        // JPEG
        let img = image::RgbImage::from_pixel(48, 48, image::Rgb([120, 130, 140]));
        let mut jpg = Vec::new();
        let mut enc = JpegEncoder::new_with_quality(&mut jpg, 85);
        enc.encode(img.as_raw(), 48, 48, image::ExtendedColorType::Rgb8).unwrap();
        let (w, h, _) = decode_photo_rgb(&jpg).unwrap();
        assert_eq!((w, h), (48, 48));
    }

    #[test]
    fn rejects_unsupported_and_garbage() {
        let err = decode_photo_rgb(b"not an image at all").unwrap_err();
        assert!(matches!(err, CoreError::InvalidPhoto { .. }));
        // GIF header: recognized format but not supported by this build/allow-list
        let gif = b"GIF89a\x01\x00\x01\x00\x00\x00\x00;";
        let err = decode_photo_rgb(gif).unwrap_err();
        assert!(matches!(err, CoreError::InvalidPhoto { .. }), "{err:?}");
    }

    #[test]
    fn resize_and_gray_dimensions() {
        let rgb = vec![128u8; 640 * 480 * 3];
        let small = resize_rgb_to(&rgb, 640, 480, 320, 180).unwrap();
        assert_eq!(small.len(), 320 * 180 * 3);
        let gray = gray_320x180(&rgb, 640, 480).unwrap();
        assert_eq!(gray.len(), 320 * 180);
        assert!(gray.iter().all(|&v| v == 128), "flat gray stays flat");
    }

    #[test]
    fn blur_score_separates_sharp_and_flat() {
        // checkerboard: high Laplacian variance; flat gray: zero.
        let (w, h) = (112u32, 112u32);
        let mut sharp = vec![0u8; (w * h * 3) as usize];
        for y in 0..h {
            for x in 0..w {
                let v = if (x / 4 + y / 4) % 2 == 0 { 10 } else { 240 };
                let o = ((y * w + x) * 3) as usize;
                sharp[o] = v;
                sharp[o + 1] = v;
                sharp[o + 2] = v;
            }
        }
        let flat = vec![128u8; (w * h * 3) as usize];
        let s_sharp = laplacian_variance_rgb(&sharp, w, h);
        let s_flat = laplacian_variance_rgb(&flat, w, h);
        assert!(s_sharp > 1000.0, "sharp score {s_sharp}");
        assert!(s_flat < 0.001, "flat score {s_flat}");
    }

    #[test]
    fn exif_orientation_is_applied() {
        // 4x2 JPEG with an EXIF orientation tag = 6 (rotate 90 CW): decoded dimensions become 2x4.
        let img = image::RgbImage::from_fn(4, 2, |x, y| {
            if x == 0 && y == 0 { image::Rgb([255, 0, 0]) } else { image::Rgb([30, 60, 90]) }
        });
        let mut jpg = Vec::new();
        let mut enc = JpegEncoder::new_with_quality(&mut jpg, 100);
        enc.encode(img.as_raw(), 4, 2, image::ExtendedColorType::Rgb8).unwrap();
        assert_eq!(&jpg[..2], &[0xFF, 0xD8], "SOI");
        // APP1 Exif payload: 'Exif\0\0' + TIFF header (II, 42, IFD0 at 8) + one IFD entry (Orientation=6).
        let mut payload: Vec<u8> = Vec::new();
        payload.extend_from_slice(b"Exif\0\0");
        payload.extend_from_slice(b"II");
        payload.extend_from_slice(&42u16.to_le_bytes());
        payload.extend_from_slice(&8u32.to_le_bytes());
        payload.extend_from_slice(&1u16.to_le_bytes()); // entry count
        payload.extend_from_slice(&0x0112u16.to_le_bytes()); // Orientation
        payload.extend_from_slice(&3u16.to_le_bytes()); // SHORT
        payload.extend_from_slice(&1u32.to_le_bytes()); // count
        payload.extend_from_slice(&6u16.to_le_bytes()); // value = 6
        payload.extend_from_slice(&0u16.to_le_bytes());
        payload.extend_from_slice(&0u32.to_le_bytes()); // next IFD
        let mut with_exif: Vec<u8> = Vec::new();
        with_exif.extend_from_slice(&jpg[..2]);
        with_exif.extend_from_slice(&[0xFF, 0xE1]);
        with_exif.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
        with_exif.extend_from_slice(&payload);
        with_exif.extend_from_slice(&jpg[2..]);

        let (w, h, rgb) = decode_photo_rgb(&with_exif).unwrap();
        assert_eq!((w, h), (2, 4), "orientation 6 swaps width/height");
        // Original top-left red pixel moves to the top-right corner after a 90-degree clockwise rotation.
        let o = ((0 * w + 1) * 3) as usize;
        assert!(rgb[o] > 180 && rgb[o + 1] < 80 && rgb[o + 2] < 80, "rotated pixel: {:?}", &rgb[o..o + 3]);

        // Without the EXIF segment the original orientation (4x2) is kept.
        let (w0, h0, _) = decode_photo_rgb(&jpg).unwrap();
        assert_eq!((w0, h0), (4, 2));
    }

    #[test]
    fn jpeg_roundtrip() {
        let rgb = vec![200u8; 112 * 112 * 3];
        let jpg = encode_jpeg_rgb(&rgb, 112, 112, 90).unwrap();
        let (w, h, dec) = decode_jpeg_rgb(&jpg).unwrap();
        assert_eq!((w, h), (112, 112));
        assert_eq!(dec.len(), 112 * 112 * 3);
    }
}
