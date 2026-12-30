//! Error type shared by all `boss-core` modules.

use std::fmt;

/// All errors that the core library can return.
#[derive(Debug)]
pub enum CoreError {
    /// Filesystem failure with context (path / operation).
    Io { context: String, detail: String },
    /// The photo could not be decoded, is not one of JPG/PNG/BMP/WebP, or is otherwise invalid.
    InvalidPhoto { detail: String },
    /// A photo exceeds the 20 MB limit.
    PhotoTooLarge { bytes: usize, limit: usize },
    /// No face was found in the photo.
    NoFace,
    /// More than one face was found; only single-person photos are accepted for learning.
    MultipleFaces { count: usize },
    /// Profile name is empty after trimming.
    NameEmpty,
    /// Profile name is longer than 30 characters.
    NameTooLong { len: usize },
    /// Another profile already uses this name.
    DuplicateName { name: String },
    /// A profile with this id does not exist.
    ProfileNotFound { id: String },
    /// A profile id contains characters that are not allowed in a file name.
    InvalidProfileId { id: String },
    /// A profile already holds the maximum number of learned photos (10).
    TooManyPhotos { max: usize },
    /// A stored profile could not be decrypted or parsed; the UI may offer deleting/resetting it.
    CorruptProfile { id: String, detail: String },
    /// Windows DPAPI failed.
    Encryption { detail: String },
    /// A model file is missing, unreadable or not a valid ONNX model.
    Model { path: String, detail: String },
    /// ONNX Runtime could not be loaded or initialized.
    Runtime { detail: String },
    /// Camera / Media Foundation failure.
    Camera(crate::camera::CameraError),
    /// Settings file could not be parsed or written.
    Settings { detail: String },
    /// Engine configuration / lifecycle failure.
    Engine { detail: String },
}

/// Convenience alias used throughout the crate.
pub type Result<T> = std::result::Result<T, CoreError>;

impl CoreError {
    /// Build an [`CoreError::Io`] from any error with a short context string.
    pub fn io(context: impl Into<String>, err: impl fmt::Display) -> Self {
        CoreError::Io { context: context.into(), detail: err.to_string() }
    }

    /// Short machine-friendly kind name (for logs; never contains image data).
    pub fn kind(&self) -> &'static str {
        match self {
            CoreError::Io { .. } => "io",
            CoreError::InvalidPhoto { .. } => "invalid_photo",
            CoreError::PhotoTooLarge { .. } => "photo_too_large",
            CoreError::NoFace => "no_face",
            CoreError::MultipleFaces { .. } => "multiple_faces",
            CoreError::NameEmpty => "name_empty",
            CoreError::NameTooLong { .. } => "name_too_long",
            CoreError::DuplicateName { .. } => "duplicate_name",
            CoreError::ProfileNotFound { .. } => "profile_not_found",
            CoreError::InvalidProfileId { .. } => "invalid_profile_id",
            CoreError::TooManyPhotos { .. } => "too_many_photos",
            CoreError::CorruptProfile { .. } => "corrupt_profile",
            CoreError::Encryption { .. } => "encryption",
            CoreError::Model { .. } => "model",
            CoreError::Runtime { .. } => "runtime",
            CoreError::Camera(_) => "camera",
            CoreError::Settings { .. } => "settings",
            CoreError::Engine { .. } => "engine",
        }
    }
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CoreError::Io { context, detail } => write!(f, "io error ({context}): {detail}"),
            CoreError::InvalidPhoto { detail } => write!(f, "invalid photo: {detail}"),
            CoreError::PhotoTooLarge { bytes, limit } => write!(f, "photo is too large: {bytes} bytes (limit {limit} bytes)"),
            CoreError::NoFace => write!(f, "no face detected in the photo"),
            CoreError::MultipleFaces { count } => write!(f, "{count} faces detected; please provide a single-person photo"),
            CoreError::NameEmpty => write!(f, "profile name is empty"),
            CoreError::NameTooLong { len } => write!(f, "profile name is too long: {len} characters (limit 30)"),
            CoreError::DuplicateName { name } => write!(f, "a profile named \"{name}\" already exists"),
            CoreError::ProfileNotFound { id } => write!(f, "profile {id} does not exist"),
            CoreError::InvalidProfileId { id } => write!(f, "invalid profile id: {id:?}"),
            CoreError::TooManyPhotos { max } => write!(f, "a profile can hold at most {max} photos"),
            CoreError::CorruptProfile { id, detail } => write!(f, "profile {id} is corrupt: {detail}"),
            CoreError::Encryption { detail } => write!(f, "DPAPI encryption error: {detail}"),
            CoreError::Model { path, detail } => write!(f, "model error ({path}): {detail}"),
            CoreError::Runtime { detail } => write!(f, "ONNX Runtime error: {detail}"),
            CoreError::Camera(e) => write!(f, "camera error: {e}"),
            CoreError::Settings { detail } => write!(f, "settings error: {detail}"),
            CoreError::Engine { detail } => write!(f, "engine error: {detail}"),
        }
    }
}

impl std::error::Error for CoreError {}

impl From<crate::camera::CameraError> for CoreError {
    fn from(e: crate::camera::CameraError) -> Self {
        CoreError::Camera(e)
    }
}

