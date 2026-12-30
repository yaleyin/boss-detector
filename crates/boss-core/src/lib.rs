//! # Boss Detector core library
//!
//! Pure Rust (no Tauri dependency) production core for Boss Detector:
//! - [`camera`] / [`dshow`]: device enumeration, status classification, DirectShow capture
//!   (C920/BRIO, virtual cameras skipped), plus mock frame sources for tests;
//! - [`face`]: SCRFD-500M + ArcFace `w600k_mbf` pipeline on `ort` (ONNX Runtime loaded dynamically),
//!   with model paths supplied by the caller;
//! - [`motion`] / [`matcher`]: 320x180 grayscale motion gate (single-frame strong wake or two-frame weak
//!   confirmation, thresholds adaptable to the idle noise floor) and the match confirmation / cooldown /
//!   re-arm policy;
//! - [`profile`] / [`store`]: photo validation (JPG/PNG/BMP/WebP, EXIF orientation, 20 MB limit, one-face
//!   rule, quality warnings, 112x112 thumbnail), DPAPI (CurrentUser) encrypted profiles with atomic writes,
//!   settings;
//! - [`engine`]: the detection state machine (StartScan / Idle / DeepIdle / Active / Paused / CameraLost)
//!   with a bounded single-thread worker, camera reconnect back-off and status/alert events.
//!
//! ## Typical host flow
//! ```no_run
//! use boss_core::*;
//! use std::path::Path;
//! use std::time::Duration;
//!
//! # fn main() -> boss_core::Result<()> {
//! // 1. Runtime + model locations are supplied by the host (installed resource dir).
//! init_ort(Path::new("C:/app/resources/ort/onnxruntime.dll"))?;
//! let det = Path::new("C:/app/resources/models/detection/model.onnx");
//! let rec = Path::new("C:/app/resources/models/recognition/model.onnx");
//! let match_cfg = MatchConfig::default();
//! let mut engine = FaceEngine::new(det, rec, 640, 2)?;
//!
//! // 2. Learning: validate/name/learn each photo, then save the encrypted profile.
//! let store = ProfileStore::open_default()?;
//! let name = validate_name("Boss", &store.existing_names(), None)?;
//! let bytes = std::fs::read("boss.jpg").map_err(|e| CoreError::io("read boss.jpg", e))?;
//! let photo = learn_photo(&bytes, &mut engine, &match_cfg)?;
//! let mut profile = Profile::new(name, profile::now_unix_ms());
//! profile.add_photo(&photo, profile::now_unix_ms())?;
//! store.save(&profile)?;
//! drop(engine);
//!
//! // 3. Settings and detection: start the engine, react to events.
//! let settings_store = SettingsStore::open_default()?;
//! let settings = settings_store.load()?;
//! let tuning = EngineTuning::default();
//! let det_size = tuning.det_size;
//! let threads = tuning.intra_threads;
//! let config = EngineConfig {
//!     tuning,
//!     match_cfg: MatchConfig::default(),
//!     camera_factory: Box::new(|| camera::open_first_camera(DEFAULT_CAPTURE_WIDTH, DEFAULT_CAPTURE_HEIGHT, DEFAULT_CAPTURE_FPS)),
//!     analyzer_factory: Box::new(move || Box::new(ModelAnalyzer::new(det, rec, det_size, threads, &MatchConfig::default()))),
//! };
//! let engine_handle = Engine::start(config, profile, settings, move |event| {
//!     // Tauri layer: map CoreEvent to app.emit("engine-status-changed" | "camera-status-changed" | "alert-triggered")
//!     let _ = event;
//! })?;
//! engine_handle.pause();
//! engine_handle.resume();
//! engine_handle.stop();
//! # Ok(()) }
//! ```

pub mod camera;
pub mod config;
pub mod dshow;
pub mod engine;
pub mod error;
pub mod face;
pub mod imgutil;
pub mod matcher;
pub mod motion;
pub mod profile;
pub mod store;

pub use camera::{CameraError, CameraInfo, CameraStatus, Frame, FrameSource, PixelFormat};
pub use config::{EngineTuning, MatchConfig, Sensitivity};
pub use engine::{
    AnalyzerFactory, CameraFactory, CoreEvent, Engine, EngineConfig, EngineMode, EngineStatus,
    DEFAULT_CAPTURE_FPS, DEFAULT_CAPTURE_HEIGHT, DEFAULT_CAPTURE_WIDTH,
};
pub use error::{CoreError, Result};
pub use face::{init_ort, FaceAnalyzer, FaceEngine, ModelAnalyzer};
pub use matcher::{AlertDecision, AlertKind, MatchOutcome, MatchState};
pub use motion::{MotionConfig, MotionDecision, MotionGate, MotionMetrics};
pub use profile::{
    assess_quality, learn_photo, validate_name, LearnedPhoto, PhotoQuality, Profile, QualityWarning,
};
pub use store::{
    data_dir, dpapi_protect, dpapi_unprotect, CorruptProfile, LanguagePref, ProfileList, ProfileStore,
    ProfileSummary, Settings, SettingsStore,
};