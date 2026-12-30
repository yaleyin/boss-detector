//! Profile model, photo learning (validation → detect/align/embed → quality) and name rules.

use crate::config::MatchConfig;
use crate::error::{CoreError, Result};
use crate::face::{FaceEngine, ALIGNED_SIZE};
use crate::imgutil::{decode_photo_rgb, encode_jpeg_rgb, laplacian_variance_rgb};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Maximum accepted size of one enrollment photo (20 MB).
pub const MAX_PHOTO_BYTES: usize = 20 * 1024 * 1024;
/// Maximum number of learned photos / embeddings per profile.
pub const MAX_PHOTOS_PER_PROFILE: usize = 10;
/// Maximum profile-name length in Unicode scalar values.
pub const NAME_MAX_CHARS: usize = 30;
/// Faces whose short side (in original photo pixels) is below this get a "too small" quality warning.
pub const FACE_TOO_SMALL_PX: f32 = 80.0;
/// Aligned-face Laplacian variance below which a "blurry" warning is emitted.
pub const BLUR_SCORE_LOW: f32 = 60.0;
/// Detection score below which a "low detection score" warning is emitted.
pub const LOW_DET_SCORE: f32 = 0.60;
/// JPEG quality for the 112x112 profile thumbnail.
pub const THUMBNAIL_JPEG_QUALITY: u8 = 88;

/// Non-fatal quality warnings shown during learning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QualityWarning {
    /// The face is small in the source photo; prefer a closer photo.
    FaceTooSmall,
    /// The aligned face looks blurry.
    Blurry,
    /// Detection confidence is low.
    LowDetScore,
}

/// Quality measurements and warnings for one enrollment photo.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PhotoQuality {
    /// Short side of the detected face box in source pixels.
    pub face_px: f32,
    /// SCRFD detection score.
    pub det_score: f32,
    /// Laplacian variance of the aligned 112x112 face (higher = sharper).
    pub blur_score: f32,
    /// Warnings derived from the measurements.
    pub warnings: Vec<QualityWarning>,
}

/// Turn raw measurements into a [`PhotoQuality`] with warnings.
pub fn assess_quality(face_px: f32, det_score: f32, blur_score: f32) -> PhotoQuality {
    let mut warnings = Vec::new();
    if face_px < FACE_TOO_SMALL_PX {
        warnings.push(QualityWarning::FaceTooSmall);
    }
    if blur_score < BLUR_SCORE_LOW {
        warnings.push(QualityWarning::Blurry);
    }
    if det_score < LOW_DET_SCORE {
        warnings.push(QualityWarning::LowDetScore);
    }
    PhotoQuality { face_px, det_score, blur_score, warnings }
}

/// Result of learning one photo: embedding, aligned image, thumbnail and quality.
#[derive(Debug, Clone)]
pub struct LearnedPhoto {
    /// L2-normalized 512-d embedding.
    pub embedding: Vec<f32>,
    /// Aligned 112x112 RGB8 image.
    pub aligned: Vec<u8>,
    /// JPEG bytes of the 112x112 aligned face (stored encrypted in the profile).
    pub thumbnail_jpeg: Vec<u8>,
    /// Quality measurements and warnings.
    pub quality: PhotoQuality,
}

/// Stored profile. `embeddings` + `thumbnail_jpeg` are encrypted with DPAPI (CurrentUser) by the store;
/// the original enrollment photos never leave memory and are never written to disk.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    /// File-safe identifier (`[a-z0-9-]`).
    pub id: String,
    /// Display name, 1-30 characters, unique.
    pub name: String,
    /// Creation time (Unix ms).
    pub created_at_ms: u64,
    /// Last modification time (Unix ms).
    pub updated_at_ms: u64,
    /// Feature vectors, one per learned photo (at most [`MAX_PHOTOS_PER_PROFILE`]).
    pub embeddings: Vec<Vec<f32>>,
    /// Optional 112x112 JPEG thumbnail of the most recent learned face.
    #[serde(default)]
    pub thumbnail_jpeg: Option<Vec<u8>>,
}

static ID_SEQ: AtomicU64 = AtomicU64::new(0);

/// Current wall-clock time in Unix milliseconds.
pub fn now_unix_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Generate a unique, file-safe profile id (lowercase hex + dashes).
pub fn generate_profile_id(now_ms: u64) -> String {
    let seq = ID_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id() as u64;
    format!("p{now_ms:x}-{pid:x}-{seq:x}")
}

impl Profile {
    /// Create an empty profile with a generated id.
    pub fn new(name: impl Into<String>, now_ms: u64) -> Self {
        Self {
            id: generate_profile_id(now_ms),
            name: name.into(),
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
            embeddings: Vec::new(),
            thumbnail_jpeg: None,
        }
    }

    /// Append a learned photo's embedding and refresh the thumbnail. Fails after 10 photos.
    pub fn add_photo(&mut self, photo: &LearnedPhoto, now_ms: u64) -> Result<()> {
        if self.embeddings.len() >= MAX_PHOTOS_PER_PROFILE {
            return Err(CoreError::TooManyPhotos { max: MAX_PHOTOS_PER_PROFILE });
        }
        self.embeddings.push(photo.embedding.clone());
        self.thumbnail_jpeg = Some(photo.thumbnail_jpeg.clone());
        self.updated_at_ms = now_ms;
        Ok(())
    }

    /// Number of learned photos/embeddings.
    pub fn photo_count(&self) -> usize {
        self.embeddings.len()
    }
}

/// Validate and trim a profile name: 1-30 characters, not empty, not a duplicate of another profile.
/// `except_name` lets an edit keep its own existing name.
pub fn validate_name(raw: &str, existing_names: &[String], except_name: Option<&str>) -> Result<String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(CoreError::NameEmpty);
    }
    let len = name.chars().count();
    if len > NAME_MAX_CHARS {
        return Err(CoreError::NameTooLong { len });
    }
    let except_trimmed = except_name.map(|s| s.trim());
    if let Some(existing) = existing_names.iter().map(|s| s.trim()).find(|s| *s == name) {
        if Some(existing) != except_trimmed {
            return Err(CoreError::DuplicateName { name: name.to_string() });
        }
    }
    Ok(name.to_string())
}

/// Validate a profile id for use as a file name: non-empty, at most 64 chars, `[a-z0-9-]` only.
pub fn validate_profile_id(id: &str) -> Result<()> {
    let ok = !id.is_empty()
        && id.len() <= 64
        && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(CoreError::InvalidProfileId { id: id.to_string() })
    }
}

/// Learn one photo: enforce the 20 MB limit, decode with EXIF orientation, require exactly one face,
/// align + embed it, measure quality and build the 112x112 thumbnail. The original bytes are not stored.
pub fn learn_photo(bytes: &[u8], engine: &mut FaceEngine, cfg: &MatchConfig) -> Result<LearnedPhoto> {
    if bytes.len() > MAX_PHOTO_BYTES {
        return Err(CoreError::PhotoTooLarge { bytes: bytes.len(), limit: MAX_PHOTO_BYTES });
    }
    let (w, h, rgb) = decode_photo_rgb(bytes)?;
    let (mut faces, _timings) = engine.detect_and_embed(&rgb, w, h, cfg.det_score_thresh, cfg.nms_thresh, 0.0)?;
    match faces.len() {
        0 => return Err(CoreError::NoFace),
        1 => {}
        n => return Err(CoreError::MultipleFaces { count: n }),
    }
    let face = faces.pop().expect("single face");
    let face_px = (face.det.bbox[2] - face.det.bbox[0]).abs().min((face.det.bbox[3] - face.det.bbox[1]).abs());
    let blur_score = laplacian_variance_rgb(&face.aligned, ALIGNED_SIZE as u32, ALIGNED_SIZE as u32);
    let quality = assess_quality(face_px, face.det.score, blur_score);
    let thumbnail_jpeg = encode_jpeg_rgb(&face.aligned, ALIGNED_SIZE as u32, ALIGNED_SIZE as u32, THUMBNAIL_JPEG_QUALITY)?;
    Ok(LearnedPhoto { embedding: face.embedding, aligned: face.aligned, thumbnail_jpeg, quality })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_rules() {
        assert_eq!(validate_name("  张三  ", &[], None).unwrap(), "张三");
        assert!(matches!(validate_name("   ", &[], None), Err(CoreError::NameEmpty)));
        assert!(matches!(validate_name(&"a".repeat(31), &[], None), Err(CoreError::NameTooLong { len: 31 })));
        assert_eq!(validate_name(&"a".repeat(30), &[], None).unwrap().len(), 30);
        // 30 CJK characters are fine (char count, not bytes)
        let cjk = "汉".repeat(30);
        assert!(validate_name(&cjk, &[], None).is_ok());
        // duplicates are detected after trimming
        let existing = vec!["Boss".to_string(), " 李四 ".to_string()];
        assert!(matches!(validate_name(" Boss ", &existing, None), Err(CoreError::DuplicateName { .. })));
        assert!(matches!(validate_name("李四", &existing, None), Err(CoreError::DuplicateName { .. })));
        // editing the same profile may keep its name
        assert_eq!(validate_name("Boss", &existing, Some("Boss")).unwrap(), "Boss");
        assert!(validate_name("Other", &existing, None).is_ok());
    }

    #[test]
    fn profile_ids_are_file_safe_and_unique() {
        let a = generate_profile_id(1_700_000_000_000);
        let b = generate_profile_id(1_700_000_000_000);
        assert_ne!(a, b);
        assert!(validate_profile_id(&a).is_ok(), "{a}");
        assert!(validate_profile_id("../evil").is_err());
        assert!(validate_profile_id("UPPER").is_err());
        assert!(validate_profile_id("").is_err());
        assert!(validate_profile_id(&"a".repeat(65)).is_err());
    }

    #[test]
    fn photo_limit_is_enforced() {
        let mut p = Profile::new("Boss", 1);
        let thumb = vec![1u8, 2, 3];
        let learned = LearnedPhoto {
            embedding: vec![0.1; 512],
            aligned: vec![0; ALIGNED_SIZE * ALIGNED_SIZE * 3],
            thumbnail_jpeg: thumb,
            quality: assess_quality(200.0, 0.9, 200.0),
        };
        for i in 0..MAX_PHOTOS_PER_PROFILE {
            p.add_photo(&learned, 100 + i as u64).unwrap();
        }
        assert_eq!(p.photo_count(), MAX_PHOTOS_PER_PROFILE);
        assert!(matches!(p.add_photo(&learned, 999), Err(CoreError::TooManyPhotos { max: 10 })));
        assert_eq!(p.updated_at_ms, 100 + (MAX_PHOTOS_PER_PROFILE as u64 - 1));
        assert!(p.thumbnail_jpeg.is_some());
    }

    #[test]
    fn quality_warnings() {
        let good = assess_quality(200.0, 0.9, 300.0);
        assert!(good.warnings.is_empty());
        let small = assess_quality(60.0, 0.9, 300.0);
        assert_eq!(small.warnings, vec![QualityWarning::FaceTooSmall]);
        let blurry = assess_quality(200.0, 0.9, 10.0);
        assert_eq!(blurry.warnings, vec![QualityWarning::Blurry]);
        let all = assess_quality(20.0, 0.4, 5.0);
        assert_eq!(all.warnings.len(), 3);
    }
}
