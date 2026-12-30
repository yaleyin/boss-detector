//! Production backend: wires crates/boss-core into the shell's CoreBackend boundary.
//!
//! Mapping summary (see crates/boss-core/README.md):
//! - camera: boss_core::camera::probe_camera_status (DirectShow enumeration, never opens the camera)
//! - learning: boss_core::profile::learn_photo + imgutil preview/thumbnail; pending photos stay in memory
//! - profiles: boss_core::store::ProfileStore (DPAPI CurrentUser, atomic writes); corrupt files are listed
//! - settings: boss_core::store::SettingsStore (settings.json)
//! - detection: boss_core::engine::Engine (DirectShow camera + ORT models + motion/matcher state machine);
//!   CoreEvent is mapped onto the shell's BackendEvent (engine-status-changed / camera-status-changed /
//!   alert-triggered), and the latest status is cached for get_engine_status.
//!
//! Concurrency: long-running work happens on the core's own threads. The engine handler runs on the
//! engine thread; it updates the cached status, releases the lock and only then calls the sink.

use boss_core::camera::{CameraError, FrameSource, SharedFrameHandle, SharedFrameSource};
use boss_core::engine::{
    AnalyzerFactory, CameraFactory, CoreEvent, Engine, EngineConfig, EngineMode as CoreEngineMode,
    EngineStatus as CoreEngineStatus,
};
use boss_core::face::{FaceEngine, ModelAnalyzer};
use boss_core::profile::{learn_photo, now_unix_ms, validate_name, LearnedPhoto, Profile};
use boss_core::store::{ProfileStore, SettingsStore};
use boss_core::{
    camera, imgutil, CameraStatus as CoreCameraStatus, CoreError, Frame, Sensitivity as CoreSensitivity,
    Settings as CoreSettings,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::adapter::*;
use crate::i18n::{self, Lang};

const MAX_PHOTOS: usize = 10;

/// Self-test camera: a shared still frame returned on every read, plus an optional "other"
/// identity frame used to verify the 30 s leave/re-arm cooldown. Only present when the binary
/// is launched with --selftest and BOSS_DETECTOR_TEST_CAMERA_IMAGE is set.
struct TestCamera {
    handle: SharedFrameHandle,
    target: Frame,
    other: Option<Frame>,
}

struct Inner {
    data_dir: PathBuf,
    pending: HashMap<String, LearnedPhoto>,
    engine: Option<Engine>,
    status: EngineStatus,
    current_profile: Option<ProfileRef>,
    corrupt: Vec<CorruptProfileInfo>,
    resume_profile_id: Option<String>,
}

pub struct CoreBackendAdapter {
    data_dir: PathBuf,
    store: ProfileStore,
    settings_store: SettingsStore,
    #[allow(dead_code)]
    ort_dll: Option<PathBuf>,
    det_model: Option<PathBuf>,
    rec_model: Option<PathBuf>,
    sink: EventSink,
    test_camera: Option<TestCamera>,
    /// Set when the engine reports a fatal runtime error; cleared on the next start.
    failing: Arc<AtomicBool>,
    /// Lazily loaded model sessions reused across add_photos calls in one learning
    /// session (dropped on save_profile, after 120 s idle, or on shutdown to keep idle memory low).
    learn_engine: Mutex<Option<(FaceEngine, Instant)>>,
    /// Test-only (--selftest): forces the camera preflight to fail with this error (selftest hook).
    selftest_camera_error: Option<CameraError>,
    /// Test-only (--selftest): detection model path used only by the start preflight, so the
    /// model-load failure path can be exercised while learning still uses the real model.
    selftest_bad_det_model: Option<PathBuf>,
    settings: Mutex<Settings>,
    /// Cached effective UI language shared with `AppState` (`Lang::as_u8`); updated on
    /// `update_settings`, read by every user-visible message at the time it is generated.
    lang: Arc<AtomicU8>,
    inner: Arc<Mutex<Inner>>,
    seq: AtomicU64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct StoredSession {
    resume_profile_id: Option<String>,
}

fn read_session(data_dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(data_dir.join("session.json")).ok()?;
    let parsed: StoredSession = serde_json::from_str(&text).ok()?;
    parsed.resume_profile_id
}

fn write_session(data_dir: &Path, id: Option<&str>) -> std::io::Result<()> {
    std::fs::create_dir_all(data_dir)?;
    let payload = StoredSession { resume_profile_id: id.map(|v| v.to_string()) };
    std::fs::write(data_dir.join("session.json"), serde_json::to_vec(&payload)?)
}

// ---------------------------------------------------------------------------
// Core -> shell mapping
// ---------------------------------------------------------------------------

fn map_camera_status(status: CoreCameraStatus) -> CameraStatus {
    match status {
        CoreCameraStatus::Connected { name } => CameraStatus::Connected { name },
        CoreCameraStatus::NoCamera => CameraStatus::NoCamera,
        CoreCameraStatus::Busy => CameraStatus::Busy,
        CoreCameraStatus::AccessDenied => CameraStatus::AccessDenied,
        CoreCameraStatus::Error { message } => CameraStatus::Error { message },
    }
}

fn map_engine_status(status: &CoreEngineStatus) -> EngineStatus {
    match status {
        CoreEngineStatus::Stopped => EngineStatus::Stopped,
        CoreEngineStatus::Monitoring { profile_id, profile_name, mode } => EngineStatus::Monitoring {
            profile: ProfileRef { id: profile_id.clone(), name: profile_name.clone() },
            mode: match mode {
                CoreEngineMode::StartScan => EngineMode::Scanning,
                CoreEngineMode::Active => EngineMode::Active,
                CoreEngineMode::Idle => EngineMode::Idle,
                CoreEngineMode::DeepIdle => EngineMode::DeepIdle,
            },
        },
        CoreEngineStatus::Paused { profile_id, profile_name, reason } => EngineStatus::Paused {
            reason: reason.clone(),
            profile: Some(ProfileRef { id: profile_id.clone(), name: profile_name.clone() }),
        },
        CoreEngineStatus::CameraLost { profile_id, profile_name, .. } => EngineStatus::CameraLost {
            profile: ProfileRef { id: profile_id.clone(), name: profile_name.clone() },
            retrying: true,
        },
    }
}

fn map_sensitivity(s: Sensitivity) -> CoreSensitivity {
    match s {
        Sensitivity::Strict => CoreSensitivity::Strict,
        Sensitivity::Balanced => CoreSensitivity::Balanced,
        Sensitivity::Lenient => CoreSensitivity::Loose,
    }
}

/// Core settings -> shell settings (includes the seven timing fields).
fn settings_from_core(s: &CoreSettings) -> Settings {
    Settings {
        sound: s.sound_enabled,
        sensitivity: unmap_sensitivity(s.sensitivity),
        autostart: s.autostart,
        language: Language::from_core(s.language),
        leave_cooldown_secs: s.leave_cooldown_secs,
        confirm_window_ms: s.confirm_window_ms,
        scan_duration_secs: s.scan_duration_secs,
        active_exit_after_secs: s.active_exit_after_secs,
        deep_idle_after_secs: s.deep_idle_after_secs,
        heartbeat_secs: s.heartbeat_secs,
        popup_auto_close_secs: s.popup_auto_close_secs,
    }
}

/// Shell settings -> core settings (the reverse mapping; caller validates first).
fn settings_to_core(s: &Settings) -> CoreSettings {
    CoreSettings {
        sound_enabled: s.sound,
        sensitivity: map_sensitivity(s.sensitivity),
        autostart: s.autostart,
        language: s.language.to_core(),
        leave_cooldown_secs: s.leave_cooldown_secs,
        confirm_window_ms: s.confirm_window_ms,
        scan_duration_secs: s.scan_duration_secs,
        active_exit_after_secs: s.active_exit_after_secs,
        deep_idle_after_secs: s.deep_idle_after_secs,
        heartbeat_secs: s.heartbeat_secs,
        popup_auto_close_secs: s.popup_auto_close_secs,
    }
}

fn unmap_sensitivity(s: CoreSensitivity) -> Sensitivity {
    match s {
        CoreSensitivity::Strict => Sensitivity::Strict,
        CoreSensitivity::Balanced => Sensitivity::Balanced,
        CoreSensitivity::Loose => Sensitivity::Lenient,
    }
}

/// Convert core errors into the concise user-facing messages the UI shows, in the current language.
fn map_core_err(lang: Lang, e: &CoreError) -> String {
    i18n::core_error(lang, e)
}
fn data_url_jpeg(jpeg: &[u8]) -> String {
    format!("data:image/jpeg;base64,{}", b64_encode(jpeg))
}

fn summary_from_core(s: &boss_core::store::ProfileSummary) -> ProfileSummary {
    ProfileSummary {
        id: s.id.clone(),
        name: s.name.clone(),
        feature_count: s.photo_count,
        photo_count: s.photo_count,
        created_at: format_local_datetime(s.created_at_ms),
        updated_at: format_local_datetime(s.updated_at_ms),
        thumbnail: s.thumbnail_jpeg.as_deref().map(data_url_jpeg),
    }
}

/// Build a 640x480 RGB24 frame with the photo letterboxed in the centre (self-test camera only).
fn frame_from_image(path: &Path) -> Option<Frame> {
    let bytes = std::fs::read(path).ok()?;
    let (w, h, rgb) = imgutil::decode_photo_rgb(&bytes).ok()?;
    let (tw, th) = (640u32, 480u32);
    let scale = (tw as f32 / w as f32).min(th as f32 / h as f32);
    let nw = ((w as f32 * scale).round() as u32).clamp(1, tw);
    let nh = ((h as f32 * scale).round() as u32).clamp(1, th);
    let small = imgutil::resize_rgb_to(&rgb, w, h, nw, nh).ok()?;
    let mut out = vec![0u8; (tw * th * 3) as usize];
    let ox = (tw - nw) / 2;
    let oy = (th - nh) / 2;
    for y in 0..nh {
        let dst = (((oy + y) * tw + ox) * 3) as usize;
        let src = ((y * nw) * 3) as usize;
        out[dst..dst + (nw * 3) as usize].copy_from_slice(&small[src..src + (nw * 3) as usize]);
    }
    Some(Frame::from_rgb24(tw, th, out))
}

/// Downscaled JPEG preview (max 480 px wide) of an enrollment photo; None if it cannot be decoded.
fn make_preview_data_url(bytes: &[u8]) -> Option<String> {
    let (w, h, rgb) = imgutil::decode_photo_rgb(bytes).ok()?;
    let scale = (480.0f32 / w as f32).min(1.0);
    let nw = ((w as f32 * scale).round() as u32).max(1);
    let nh = ((h as f32 * scale).round() as u32).max(1);
    let small = imgutil::resize_rgb_to(&rgb, w, h, nw, nh).ok()?;
    let jpeg = imgutil::encode_jpeg_rgb(&small, nw, nh, 78).ok()?;
    Some(data_url_jpeg(&jpeg))
}

// ---------------------------------------------------------------------------
// Adapter
// ---------------------------------------------------------------------------

impl CoreBackendAdapter {
    pub fn new(
        data_dir: PathBuf,
        ort_dll: Option<PathBuf>,
        det_model: Option<PathBuf>,
        rec_model: Option<PathBuf>,
        sink: EventSink,
        test_camera_image: Option<PathBuf>,
        test_camera_other: Option<PathBuf>,
    ) -> Self {
        let _ = std::fs::create_dir_all(&data_dir);
        let store = ProfileStore::new(data_dir.clone());
        let settings_store = SettingsStore::new(data_dir.clone());
        let settings = match settings_store.load() {
            Ok(s) => settings_from_core(&s),
            Err(e) => {
                sink(BackendEvent::Log(format!("settings_load_failed {}; using defaults", map_core_err_ref(&e))));
                Settings::default()
            }
        };
        if let Some(dll) = &ort_dll {
            match boss_core::init_ort(dll) {
                Ok(()) => sink(BackendEvent::Log(format!("ort_ready dll={}", dll.display()))),
                Err(e) => sink(BackendEvent::Log(format!("ort_init_failed {}", map_core_err_ref(&e)))),
            }
        } else {
            sink(BackendEvent::Log("ort_missing: onnxruntime.dll not found in resources".into()));
        }
        for (name, p) in [("det_model", &det_model), ("rec_model", &rec_model)] {
            match p {
                Some(path) if path.is_file() => sink(BackendEvent::Log(format!("{name}={}", path.display()))),
                Some(path) => sink(BackendEvent::Log(format!("{name}_missing path={}", path.display()))),
                None => sink(BackendEvent::Log(format!("{name}_missing"))),
            }
        }

        let test_camera = test_camera_image.as_deref().and_then(|target_path| {
            let target = frame_from_image(target_path);
            if target.is_none() {
                sink(BackendEvent::Log(format!(
                    "test_camera_image_unreadable {}",
                    target_path.display()
                )));
                return None;
            }
            let other = test_camera_other.as_deref().and_then(|p| {
                let f = frame_from_image(p);
                if f.is_none() {
                    sink(BackendEvent::Log(format!("test_camera_other_unreadable {}", p.display())));
                }
                f
            });
            let target = target?;
            sink(BackendEvent::Log(format!("test_camera_enabled target={}", target_path.display())));
            Some(TestCamera { handle: SharedFrameHandle::new(target.clone()), target, other })
        });

        let corrupt = store
            .list()
            .corrupt
            .iter()
            .map(|c| CorruptProfileInfo { id: c.id.clone(), detail: c.detail.clone() })
            .collect();
        let resume_profile_id = read_session(&data_dir);
        // Effective language at startup = resolve(persisted preference, OS UI language).
        let lang = Arc::new(AtomicU8::new(
            i18n::resolve(settings.language.to_core(), i18n::system_language()).as_u8(),
        ));
        let inner = Arc::new(Mutex::new(Inner {
            data_dir: data_dir.clone(),
            pending: HashMap::new(),
            engine: None,
            status: EngineStatus::Stopped,
            current_profile: None,
            corrupt,
            resume_profile_id,
        }));
        Self {
            data_dir,
            store,
            settings_store,
            ort_dll,
            det_model,
            rec_model,
            sink,
            test_camera,
            failing: Arc::new(AtomicBool::new(false)),
            learn_engine: Mutex::new(None),
            selftest_camera_error: None,
            selftest_bad_det_model: None,
            settings: Mutex::new(settings),
            lang,
            inner,
            seq: AtomicU64::new(0),
        }
    }

    /// Test-only (--selftest): make the camera preflight fail with a specific error so the
    /// Busy / AccessDenied / UnsupportedFormat paths can be exercised without real hardware.
    pub fn with_selftest_camera_error(mut self, error: Option<CameraError>) -> Self {
        self.selftest_camera_error = error;
        self
    }

    /// Test-only (--selftest): let the start preflight attempt to load this (corrupt) model file
    /// while learning keeps using the real model (selftest hook).
    pub fn with_selftest_bad_det_model(mut self, path: Option<PathBuf>) -> Self {
        self.selftest_bad_det_model = path;
        self
    }

    /// Shared cache handle (also kept in `AppState` so commands/tray/popup read the same value).
    pub fn lang_handle(&self) -> Arc<AtomicU8> {
        Arc::clone(&self.lang)
    }

    /// Current effective UI language (read at message-generation time).
    pub fn lang(&self) -> Lang {
        Lang::from_u8(self.lang.load(Ordering::Relaxed))
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn emit(&self, events: Vec<BackendEvent>) {
        for ev in events {
            (self.sink)(ev);
        }
    }

    fn log(&self, msg: impl Into<String>) {
        (self.sink)(BackendEvent::Log(msg.into()));
    }

    fn camera_status(&self) -> CameraStatus {
        if self.test_camera.is_some() {
            return CameraStatus::Connected { name: i18n::camera_selftest_name(self.lang()).into() };
        }
        map_camera_status(camera::probe_camera_status())
    }

    fn core_settings(&self) -> CoreSettings {
        let s = self.settings.lock().unwrap_or_else(|p| p.into_inner()).clone();
        settings_to_core(&s)
    }

    fn core_error(&self, e: CoreError) -> String {
        self.log(format!("core_error kind={} {}", e.kind(), map_core_err_ref(&e)));
        map_core_err(self.lang(), &e)
    }

    /// Delete a corrupt profile file directly. The core validates profile ids, which rejects
    /// corrupt files renamed/copied with an invalid stem; this path only accepts a single safe
    /// file stem inside <data dir>/profiles and always targets <stem>.bin.
    fn delete_corrupt_file(&self, id: &str) -> CoreResult<()> {
        let path = safe_corrupt_profile_path(&self.data_dir.join("profiles"), id, self.lang())?;
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(map_core_err(
                self.lang(),
                &CoreError::ProfileNotFound { id: id.to_string() },
            )),
            Err(e) => Err(i18n::profile_delete_file_failed(self.lang(), &e.to_string())),
        }
    }

    /// Start the detection engine. Every loadable dependency (ORT runtime, both ONNX
    /// models, profile, camera) is checked BEFORE the engine enters Monitoring or the UI destroys
    /// the main window; failures are returned as readable errors. The camera is opened
    /// once here so Busy / AccessDenied / UnsupportedFormat reach the visible main window.
    fn start_engine(&self, profile_id: &str, require_camera: bool) -> CoreResult<EngineStatus> {
        let lang = self.lang();
        let Some(det) = self.det_model.clone() else {
            return Err(i18n::model_files_missing_for_start(lang).into());
        };
        // Selftest hook: only the start preflight sees the corrupt model.
        let det = self.selftest_bad_det_model.clone().unwrap_or(det);
        let Some(rec) = self.rec_model.clone() else {
            return Err(i18n::model_files_missing_for_start(lang).into());
        };
        let Some(ort) = self.ort_dll.clone() else {
            return Err(i18n::runtime_missing_for_start(lang).into());
        };
        if !ort.is_file() {
            return Err(i18n::runtime_missing_for_start(lang).into());
        }
        if let Err(e) = boss_core::init_ort(&ort) {
            self.log(format!("preflight_ort_failed {}", map_core_err_ref(&e)));
            return Err(i18n::runtime_load_failed_for_start(lang).into());
        }
        // Engine timing and matching windows come from the persisted settings
        // (thresholds themselves stay the core defaults).
        let core_now = self.core_settings();
        let tuning = core_now.engine_tuning();
        let match_cfg = core_now.match_config();
        // A corrupt model file fails here (instead of per-frame in the worker).
        if let Err(e) = FaceEngine::new(&det, &rec, tuning.det_size, tuning.intra_threads) {
            self.log(format!("preflight_model_failed {}", map_core_err_ref(&e)));
            return Err(i18n::model_load_failed_for_start(lang).into());
        }
        let profile = match self.store.load(profile_id) {
            Ok(p) => p,
            Err(e) => return Err(self.core_error(e)),
        };
        if profile.embeddings.is_empty() {
            return Err(i18n::profile_missing_features(lang).into());
        }
        if require_camera && self.test_camera.is_none() {
            if let Some(err) = &self.selftest_camera_error {
                self.log(format!("preflight_camera_failed kind={} (selftest)", err.kind()));
                return Err(i18n::camera_start_error(lang, err));
            }
            match camera::open_first_camera(
                boss_core::DEFAULT_CAPTURE_WIDTH,
                boss_core::DEFAULT_CAPTURE_HEIGHT,
                boss_core::DEFAULT_CAPTURE_FPS,
            ) {
                Ok(cam) => {
                    drop(cam);
                    // Let DirectShow release the device before the engine reopens it.
                    std::thread::sleep(Duration::from_millis(150));
                }
                Err(e) => {
                    self.log(format!("preflight_camera_failed kind={}", e.kind()));
                    return Err(i18n::camera_start_error(lang, &e));
                }
            }
        }

        // Replace any previous engine (stop + join outside the lock).
        let previous = self.lock().engine.take();
        if let Some(mut eng) = previous {
            eng.shutdown();
        }
        self.failing.store(false, Ordering::SeqCst);
        let profile_ref = ProfileRef { id: profile.id.clone(), name: profile.name.clone() };

        // Optimistic Monitoring(scanning) so the UI/tray switch immediately; the engine's real
        // events (start_scan / idle / active / camera_lost) follow from its worker thread.
        {
            let mut g = self.lock();
            g.status = EngineStatus::Monitoring { profile: profile_ref.clone(), mode: EngineMode::Scanning };
            g.current_profile = Some(profile_ref.clone());
            g.resume_profile_id = Some(profile_ref.id.clone());
            if let Err(e) = write_session(&self.data_dir, Some(&profile_ref.id)) {
                self.log(format!("session_write_failed {e}"));
            }
        }
        self.emit(vec![BackendEvent::EngineStatus(self.engine_status())]);

        let det_size = tuning.det_size;
        let threads = tuning.intra_threads;
        let camera_factory: CameraFactory = if let Some(tc) = &self.test_camera {
            let handle = tc.handle.clone();
            Box::new(move || {
                Ok(Box::new(SharedFrameSource::new("selftest-camera", handle.clone())) as Box<dyn FrameSource>)
            })
        } else {
            Box::new(|| {
                camera::open_first_camera(
                    boss_core::DEFAULT_CAPTURE_WIDTH,
                    boss_core::DEFAULT_CAPTURE_HEIGHT,
                    boss_core::DEFAULT_CAPTURE_FPS,
                )
            })
        };
        let analyzer_cfg = match_cfg.clone();
        let analyzer_factory: AnalyzerFactory = Box::new(move || {
            Box::new(ModelAnalyzer::new(det.clone(), rec.clone(), det_size, threads, &analyzer_cfg))
        });
        let config = EngineConfig {
            tuning,
            match_cfg,
            camera_factory,
            analyzer_factory,
        };
        let inner = Arc::clone(&self.inner);
        let sink = Arc::clone(&self.sink);
        let failing = Arc::clone(&self.failing);
        let lang_arc = Arc::clone(&self.lang);
        let handler = move |event: CoreEvent| handle_core_event(&inner, &sink, &failing, &lang_arc, event);
        match Engine::start(config, profile, core_now, handler) {
            Ok(engine) => {
                let mut g = self.lock();
                g.engine = Some(engine);
                Ok(g.status.clone())
            }
            Err(e) => {
                {
                    let mut g = self.lock();
                    g.engine = None;
                    g.status = EngineStatus::Stopped;
                    g.current_profile = None;
                    let _ = write_session(&self.data_dir, None);
                }
                self.emit(vec![BackendEvent::EngineStatus(EngineStatus::Stopped)]);
                Err(i18n::engine_start_failed(lang, &self.core_error(e)))
            }
        }
    }
}

/// Validate a corrupt profile file stem and resolve it strictly inside the profiles directory.
/// Rejects empty names, `.`/`..`, any `..` substring, path separators, drive/stream colons and NUL.
fn safe_corrupt_profile_path(profiles_dir: &Path, id: &str, lang: Lang) -> CoreResult<PathBuf> {
    let bad = id.is_empty()
        || id == "."
        || id == ".."
        || id.contains("..")
        || id.contains('/')
        || id.contains('\\')
        || id.contains('\0')
        || id.contains(':');
    if bad {
        return Err(i18n::corrupt_profile_bad_name(lang).into());
    }
    let path = profiles_dir.join(format!("{id}.bin"));
    if path.parent() != Some(profiles_dir) {
        return Err(i18n::corrupt_profile_bad_name(lang).into());
    }
    Ok(path)
}

/// Quitting while paused must NOT auto-start detection on the next --autostart launch.
/// Only a session that was actively monitoring (or reconnecting) is resumed.
fn resume_after_quit_allowed(status: &EngineStatus) -> bool {
    matches!(status, EngineStatus::Monitoring { .. } | EngineStatus::CameraLost { .. })
}

fn handle_core_event(
    inner: &Arc<Mutex<Inner>>,
    sink: &EventSink,
    failing: &Arc<AtomicBool>,
    lang: &Arc<AtomicU8>,
    event: CoreEvent,
) {
    match event {
        CoreEvent::EngineStatusChanged(st) => {
            let mapped = map_engine_status(&st);
            if let Ok(mut g) = inner.lock() {
                g.status = mapped.clone();
            }
            sink(BackendEvent::EngineStatus(mapped));
        }
        CoreEvent::CameraStatusChanged(cs) => {
            sink(BackendEvent::CameraStatus(map_camera_status(cs)));
        }
        CoreEvent::AlertTriggered { profile_id, profile_name, similarity, at_unix_ms, kind } => {
            sink(BackendEvent::Alert(AlertInfo {
                profile_id,
                profile_name,
                time: format_local_hms(at_unix_ms),
                similarity: Some(similarity),
            }));
            // Only the alert kind is logged; no similarity score, no profile name.
            sink(BackendEvent::Log(format!("core_alert kind={}", kind.as_str())));
        }
        CoreEvent::EngineError { detail } => {
            // An analyzer/model failure is fatal for this detection session. Stop the engine
            // once (no per-frame retry loop, no log flood) and surface a readable error.
            // Only the first error of a failed session is logged and surfaced: the core keeps
            // reporting per frame until the worker is stopped, and neither the log nor the UI
            // should flood.
            if failing.swap(true, Ordering::SeqCst) {
                return;
            }
            sink(BackendEvent::Log(format!("engine_error detail={}", sanitize_log_text(&detail))));
            let message = i18n::engine_failure_message(Lang::from_u8(lang.load(Ordering::Relaxed)), &detail);
            sink(BackendEvent::EngineError(message));
            let inner = Arc::clone(inner);
            let sink_thread = Arc::clone(sink);
            let _ = std::thread::Builder::new()
                .name("boss-engine-fail".into())
                .spawn(move || {
                    // The handler runs on the engine thread, so stop + join must happen elsewhere.
                    std::thread::sleep(Duration::from_millis(60));
                    let engine = {
                        let mut g = inner.lock().unwrap_or_else(|p| p.into_inner());
                        g.engine.take()
                    };
                    if let Some(mut eng) = engine {
                        eng.shutdown();
                    }
                    {
                        let mut g = inner.lock().unwrap_or_else(|p| p.into_inner());
                        g.status = EngineStatus::Stopped;
                        g.current_profile = None;
                        g.resume_profile_id = None;
                        let _ = write_session(&g.data_dir, None);
                    }
                    sink_thread(BackendEvent::EngineStatus(EngineStatus::Stopped));
                });
        }
    }
}

/// Safe one-line error without consuming it (for the log line).
fn map_core_err_ref(e: &CoreError) -> String {
    match e {
        CoreError::Model { path, detail } => format!("model path={path} detail={detail}"),
        CoreError::Runtime { detail } => format!("runtime {detail}"),
        CoreError::Io { context, detail } => format!("io context={context} detail={detail}"),
        CoreError::Camera(c) => format!("camera {}", c.kind()),
        other => other.kind().to_string(),
    }
}

impl CoreBackend for CoreBackendAdapter {
    fn kind(&self) -> &'static str {
        "core"
    }

    fn get_camera_status(&self) -> CameraStatus {
        self.camera_status()
    }

    fn refresh_camera(&self) -> CameraStatus {
        let status = self.camera_status();
        self.log(format!("refresh_camera {}", camera_label(&status)));
        self.emit(vec![BackendEvent::CameraStatus(status.clone())]);
        status
    }

    fn add_photos(&self, paths: &[String]) -> CoreResult<Vec<PhotoAnalysis>> {
        let lang = self.lang();
        let Some(det) = self.det_model.clone() else {
            return Err(i18n::model_files_missing_for_learning(lang).into());
        };
        let Some(rec) = self.rec_model.clone() else {
            return Err(i18n::model_files_missing_for_learning(lang).into());
        };
        // Reuse the learning sessions across add_photos calls of one enrolment session
        // (dropped on save_profile, after 120 s idle, or on shutdown so idle memory stays low).
        let mut engine_guard = self.learn_engine.lock().unwrap_or_else(|p| p.into_inner());
        let stale = match engine_guard.as_ref() {
            Some((_, at)) => at.elapsed() > Duration::from_secs(120),
            None => true,
        };
        if stale {
            *engine_guard = None;
            // Same tuning/matching configuration as detection (from the current settings).
            let tuning = self.core_settings().engine_tuning();
            match FaceEngine::new(&det, &rec, tuning.det_size, tuning.intra_threads) {
                Ok(e) => *engine_guard = Some((e, Instant::now())),
                Err(e) => return Err(i18n::face_model_load_failed(lang, &self.core_error(e))),
            }
        }
        let cfg = self.core_settings().match_config();
        let mut results = Vec::with_capacity(paths.len());
        for path in paths {
            let seq = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
            let id = format!("ph-{}-{seq}", now_unix_ms());
            let p = Path::new(path);
            let file_name = p
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| path.clone());
            let mut item = PhotoAnalysis {
                id: id.clone(),
                file_name,
                path: path.clone(),
                status: PhotoStatus::Ok,
                message: None,
                preview_data_url: None,
                crop_data_url: None,
                quality: None,
                face_count: None,
            };
            match std::fs::metadata(p) {
                Err(_) => {
                    item.status = PhotoStatus::ReadError;
                    item.message = Some(i18n::photo_read_failed(lang).into());
                }
                Ok(meta) if meta.len() > boss_core::profile::MAX_PHOTO_BYTES as u64 => {
                    item.status = PhotoStatus::TooLarge;
                    item.message = Some(i18n::photo_too_large(lang).into());
                }
                Ok(_) => match std::fs::read(p) {
                    Err(_) => {
                        item.status = PhotoStatus::ReadError;
                        item.message = Some(i18n::photo_read_failed(lang).into());
                    }
                    Ok(bytes) => {
                        item.preview_data_url = make_preview_data_url(&bytes);
                        let (engine, at) = match engine_guard.as_mut() {
                            Some(pair) => pair,
                            None => return Err(i18n::learning_engine_unavailable(lang).into()),
                        };
                        *at = Instant::now();
                        match learn_photo(&bytes, engine, &cfg) {
                            Ok(photo) => {
                                item.status = PhotoStatus::Ok;
                                item.crop_data_url = Some(data_url_jpeg(&photo.thumbnail_jpeg));
                                item.face_count = Some(1);
                                let issues: Vec<String> = photo
                                    .quality
                                    .warnings
                                    .iter()
                                    .map(|w| i18n::quality_warning(lang, w).to_string())
                                    .collect();
                                item.quality = Some(PhotoQuality {
                                    level: if issues.is_empty() { QualityLevel::Good } else { QualityLevel::Warn },
                                    issues,
                                });
                                self.lock().pending.insert(id.clone(), photo);
                            }
                            Err(e) => match e {
                                CoreError::NoFace => {
                                    item.status = PhotoStatus::NoFace;
                                    item.message = Some(i18n::photo_no_face(lang).into());
                                    item.face_count = Some(0);
                                }
                                CoreError::MultipleFaces { count } => {
                                    item.status = PhotoStatus::MultipleFaces;
                                    item.message = Some(i18n::photo_multiple_faces(lang, count));
                                    item.face_count = Some(count as u32);
                                }
                                CoreError::PhotoTooLarge { .. } => {
                                    item.status = PhotoStatus::TooLarge;
                                    item.message = Some(i18n::photo_too_large(lang).into());
                                }
                                CoreError::InvalidPhoto { .. } => {
                                    item.status = PhotoStatus::InvalidFormat;
                                    item.message = Some(i18n::photo_invalid_format(lang).into());
                                }
                                other => {
                                    item.status = PhotoStatus::ReadError;
                                    item.message = Some(i18n::photo_analysis_failed(lang, &map_core_err(lang, &other)));
                                }
                            },
                        }
                    }
                },
            }
            results.push(item);
        }
        Ok(results)
    }

    fn save_profile(&self, name: &str, photo_ids: &[String]) -> CoreResult<ProfileSummary> {
        let lang = self.lang();
        // Enrolment finished (or abandoned and retried): release the learning model sessions.
        *self.learn_engine.lock().unwrap_or_else(|p| p.into_inner()) = None;
        let existing = self.store.existing_names();
        let validated = match validate_name(name, &existing, None) {
            Ok(v) => v,
            Err(e) => return Err(map_core_err(lang, &e)),
        };
        if photo_ids.is_empty() {
            return Err(i18n::save_no_photos(lang).into());
        }
        if photo_ids.len() > MAX_PHOTOS {
            return Err(i18n::save_too_many_photos(lang, MAX_PHOTOS));
        }
        let mut g = self.lock();
        let mut profile = Profile::new(validated, now_unix_ms());
        for id in photo_ids {
            let Some(photo) = g.pending.get(id) else {
                return Err(i18n::photo_analysis_expired(lang).into());
            };
            if let Err(e) = profile.add_photo(photo, now_unix_ms()) {
                return Err(map_core_err(lang, &e));
            }
        }
        if let Err(e) = self.store.save(&profile) {
            return Err(self.core_error(e));
        }
        g.pending.clear();
        let summary = boss_core::store::ProfileSummary {
            id: profile.id.clone(),
            name: profile.name.clone(),
            created_at_ms: profile.created_at_ms,
            updated_at_ms: profile.updated_at_ms,
            photo_count: profile.embeddings.len(),
            thumbnail_jpeg: profile.thumbnail_jpeg.clone(),
        };
        Ok(summary_from_core(&summary))
    }

    fn list_profiles(&self) -> CoreResult<Vec<ProfileSummary>> {
        let list = self.store.list();
        {
            let mut g = self.lock();
            g.corrupt = list
                .corrupt
                .iter()
                .map(|c| CorruptProfileInfo { id: c.id.clone(), detail: c.detail.clone() })
                .collect();
        }
        if !list.corrupt.is_empty() {
            self.log(format!("profiles_corrupt count={}", list.corrupt.len()));
        }
        Ok(list.profiles.iter().map(summary_from_core).collect())
    }

    fn corrupt_profiles(&self) -> Vec<CorruptProfileInfo> {
        let corrupt: Vec<CorruptProfileInfo> = self
            .store
            .list()
            .corrupt
            .iter()
            .map(|c| CorruptProfileInfo { id: c.id.clone(), detail: c.detail.clone() })
            .collect();
        self.lock().corrupt = corrupt.clone();
        corrupt
    }

    fn delete_profile(&self, id: &str) -> CoreResult<()> {
        // Deleting the profile that is being monitored stops detection first.
        let engine = {
            let mut g = self.lock();
            let is_current = g.current_profile.as_ref().map(|p| p.id == id).unwrap_or(false);
            if is_current && g.engine.is_some() {
                g.current_profile = None;
                g.resume_profile_id = None;
                let _ = write_session(&self.data_dir, None);
                g.engine.take()
            } else {
                None
            }
        };
        if let Some(mut eng) = engine {
            eng.shutdown();
            {
                let mut g = self.lock();
                g.status = EngineStatus::Stopped;
            }
            self.emit(vec![BackendEvent::EngineStatus(EngineStatus::Stopped)]);
        }
        if let Err(e) = self.store.delete(id) {
            match &e {
                // A corrupt file whose stem is not a valid profile id (uppercase, spaces,
                // non-ASCII, very long, …) is rejected by the core's id validation. Reset it via
                // a dedicated, strictly confined delete of profiles/<stem>.bin instead.
                CoreError::InvalidProfileId { .. } => self.delete_corrupt_file(id)?,
                _ => return Err(map_core_err(self.lang(), &e)),
            }
        }
        self.lock().corrupt.retain(|c| c.id != id);
        Ok(())
    }

    fn start_detection(&self, profile_id: &str) -> CoreResult<EngineStatus> {
        self.start_engine(profile_id, true)
    }

    fn stop_detection(&self) -> CoreResult<EngineStatus> {
        let engine = {
            let mut g = self.lock();
            g.current_profile = None;
            g.resume_profile_id = None;
            let _ = write_session(&self.data_dir, None);
            g.status = EngineStatus::Stopped;
            g.engine.take()
        };
        if let Some(mut eng) = engine {
            eng.shutdown();
        }
        self.emit(vec![BackendEvent::EngineStatus(EngineStatus::Stopped)]);
        Ok(EngineStatus::Stopped)
    }

    fn pause_detection(&self) -> CoreResult<EngineStatus> {
        let mut g = self.lock();
        if !matches!(g.status, EngineStatus::Monitoring { .. }) {
            return Err(i18n::no_running_detection(self.lang()).into());
        }
        let profile = g.current_profile.clone();
        if let Some(eng) = g.engine.as_ref() {
            eng.pause();
        }
        g.status = EngineStatus::Paused { reason: "user".into(), profile };
        let status = g.status.clone();
        drop(g);
        self.emit(vec![BackendEvent::EngineStatus(status.clone())]);
        Ok(status)
    }

    fn resume_detection(&self) -> CoreResult<EngineStatus> {
        let mut g = self.lock();
        if !matches!(g.status, EngineStatus::Paused { .. }) {
            return Err(i18n::no_paused_detection(self.lang()).into());
        }
        let Some(profile) = g.current_profile.clone() else {
            return Err(i18n::no_resume_target(self.lang()).into());
        };
        let Some(eng) = g.engine.as_ref() else {
            return Err(i18n::engine_not_running(self.lang()).into());
        };
        eng.resume();
        g.status = EngineStatus::Monitoring { profile, mode: EngineMode::Scanning };
        let status = g.status.clone();
        drop(g);
        self.emit(vec![BackendEvent::EngineStatus(status.clone())]);
        Ok(status)
    }

    fn engine_status(&self) -> EngineStatus {
        self.lock().status.clone()
    }

    fn auto_resume(&self) -> CoreResult<Option<EngineStatus>> {
        let Some(id) = self.lock().resume_profile_id.clone() else {
            return Ok(None);
        };
        if self.store.load(&id).is_err() {
            let _ = write_session(&self.data_dir, None);
            return Ok(None);
        }
        match self.start_engine(&id, false) {
            Ok(status) => Ok(Some(status)),
            Err(e) => {
                // A silent autostart failure would leave the user thinking detection is
                // running; surface it through the same error channel used for runtime failures.
                self.log("auto_resume_failed");
                self.emit(vec![BackendEvent::EngineError(e)]);
                Ok(None)
            }
        }
    }

    fn get_settings(&self) -> Settings {
        self.settings.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    fn update_settings(&self, settings: Settings) -> CoreResult<Settings> {
        // Strict range + cross-field validation before touching disk or memory. An invalid
        // submission returns a readable error and persists/applies nothing.
        // Validation errors use the language of the submitted settings (so a user switching to
        // English gets the error in English); the shell-facing `Language` enum already rejected an
        // unknown language value during deserialization.
        let effective_lang = i18n::resolve(settings.language.to_core(), i18n::system_language());
        validate_settings(&settings, effective_lang)?;
        let core = settings_to_core(&settings);
        if let Err(e) = self.settings_store.save(&core) {
            return Err(map_core_err(self.lang(), &e));
        }
        *self.settings.lock().unwrap_or_else(|p| p.into_inner()) = settings.clone();
        // The cached effective language follows the saved preference immediately; popups, dialogs
        // and errors generated from now on use it. No engine/camera restart.
        self.lang.store(effective_lang.as_u8(), Ordering::SeqCst);
        // Sensitivity takes effect on the next inference pass; timing is applied to the running
        // engine immediately (set_timing: no restart, no camera reopen, match state kept).
        if let Some(eng) = self.lock().engine.as_ref() {
            eng.set_sensitivity(core.sensitivity);
            eng.set_timing(&core);
        }
        Ok(settings)
    }

    fn shutdown(&self) {
        // Only an actively monitoring (or reconnecting) session is resumed on the next
        // --autostart launch. Quitting while Paused/Stopped must not open the camera by itself.
        let engine = {
            let mut g = self.lock();
            let keep_resume = resume_after_quit_allowed(&g.status);
            g.status = EngineStatus::Stopped;
            g.current_profile = None;
            if !keep_resume {
                g.resume_profile_id = None;
                let _ = write_session(&self.data_dir, None);
            }
            g.engine.take()
        };
        *self.learn_engine.lock().unwrap_or_else(|p| p.into_inner()) = None;
        if let Some(mut eng) = engine {
            eng.shutdown();
        }
    }

    fn selftest_switch_camera(&self, variant: &str) -> CoreResult<()> {
        let Some(tc) = &self.test_camera else {
            return Err(i18n::selftest_camera_disabled(self.lang()).into());
        };
        match variant {
            "target" => {
                tc.handle.set_frame(tc.target.clone());
                self.log("selftest_camera_frame target");
                Ok(())
            }
            "other" => match &tc.other {
                Some(frame) => {
                    tc.handle.set_frame(frame.clone());
                    self.log("selftest_camera_frame other");
                    Ok(())
                }
                None => Err(i18n::selftest_other_sample_missing(self.lang()).into()),
            },
            _ => Err(i18n::selftest_unknown_sample(self.lang(), variant)),
        }
    }
}

fn camera_label(status: &CameraStatus) -> String {
    match status {
        CameraStatus::Connected { name } => format!("connected name={name}"),
        CameraStatus::NoCamera => "no_camera".into(),
        CameraStatus::Busy => "busy".into(),
        CameraStatus::AccessDenied => "access_denied".into(),
        CameraStatus::Error { message } => format!("error message={message}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boss_core::config::MatchConfig;

    #[test]
    fn maps_core_engine_status_to_ui_shape() {
        let m = map_engine_status(&CoreEngineStatus::Monitoring {
            profile_id: "p1".into(),
            profile_name: "张三".into(),
            mode: CoreEngineMode::StartScan,
        });
        assert_eq!(
            m,
            EngineStatus::Monitoring {
                profile: ProfileRef { id: "p1".into(), name: "张三".into() },
                mode: EngineMode::Scanning,
            }
        );
        let lost = map_engine_status(&CoreEngineStatus::CameraLost {
            profile_id: "p1".into(),
            profile_name: "张三".into(),
            retrying: 2,
            next_retry_ms: 5000,
        });
        assert_eq!(
            lost,
            EngineStatus::CameraLost {
                profile: ProfileRef { id: "p1".into(), name: "张三".into() },
                retrying: true,
            }
        );
        let paused = map_engine_status(&CoreEngineStatus::Paused {
            profile_id: "p1".into(),
            profile_name: "张三".into(),
            reason: "user".into(),
        });
        assert_eq!(
            paused,
            EngineStatus::Paused {
                reason: "user".into(),
                profile: Some(ProfileRef { id: "p1".into(), name: "张三".into() }),
            }
        );
        assert_eq!(map_engine_status(&CoreEngineStatus::Stopped), EngineStatus::Stopped);
    }

    #[test]
    fn maps_camera_and_sensitivity() {
        assert_eq!(
            map_camera_status(CoreCameraStatus::Connected { name: "Logitech BRIO".into() }),
            CameraStatus::Connected { name: "Logitech BRIO".into() }
        );
        assert_eq!(map_camera_status(CoreCameraStatus::NoCamera), CameraStatus::NoCamera);
        assert_eq!(map_camera_status(CoreCameraStatus::Busy), CameraStatus::Busy);
        assert_eq!(map_camera_status(CoreCameraStatus::AccessDenied), CameraStatus::AccessDenied);
        assert_eq!(
            map_camera_status(CoreCameraStatus::Error { message: "x".into() }),
            CameraStatus::Error { message: "x".into() }
        );
        for s in [Sensitivity::Strict, Sensitivity::Balanced, Sensitivity::Lenient] {
            assert_eq!(unmap_sensitivity(map_sensitivity(s)), s);
        }
        assert_eq!(map_sensitivity(Sensitivity::Lenient), CoreSensitivity::Loose);
    }

    #[test]
    fn error_messages_are_user_facing() {
        assert_eq!(map_core_err(Lang::Zh, &CoreError::NoFace), "未检测到人脸，请更换清晰的正面照片");
        assert_eq!(map_core_err(Lang::Zh, &CoreError::NameEmpty), "请输入姓名（1–30 个字符）");
        assert_eq!(map_core_err(Lang::Zh, &CoreError::DuplicateName { name: "a".into() }), "已存在同名档案，请换一个名字");
        assert!(map_core_err(Lang::Zh, &CoreError::MultipleFaces { count: 2 }).contains("2 张人脸"));
        // The same errors in English contain no Chinese text.
        assert_eq!(map_core_err(Lang::En, &CoreError::NoFace), "No face detected; use a clear frontal photo");
        assert_eq!(map_core_err(Lang::En, &CoreError::NameEmpty), "Enter a name (1–30 characters)");
        assert!(map_core_err(Lang::En, &CoreError::NameTooLong { len: 31 }).contains("30 characters"));
        assert!(map_core_err(Lang::En, &CoreError::MultipleFaces { count: 2 }).contains("2 faces detected"));
        let en = map_core_err(Lang::En, &CoreError::DuplicateName { name: "a".into() });
        assert!(en.contains("already exists"), "{en}");
        assert!(!en.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)), "{en}");
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("boss-detector-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn dummy_profile(dir: &Path) -> String {
        let store = ProfileStore::new(dir);
        let mut p = Profile::new("自检测试".to_string(), now_unix_ms());
        p.embeddings.push(vec![0.0f32; 512]);
        p.updated_at_ms = p.created_at_ms;
        store.save(&p).unwrap();
        p.id
    }

    fn real_resources() -> Option<(PathBuf, PathBuf, PathBuf)> {
        let r = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources");
        let ort = r.join("ort").join("onnxruntime.dll");
        let det = r.join("models").join("detection").join("model.onnx");
        let rec = r.join("models").join("recognition").join("model.onnx");
        if ort.is_file() && det.is_file() && rec.is_file() {
            Some((ort, det, rec))
        } else {
            None
        }
    }

    fn capture_sink() -> (EventSink, Arc<Mutex<Vec<BackendEvent>>>) {
        let events: Arc<Mutex<Vec<BackendEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let sink_events = Arc::clone(&events);
        let sink: EventSink = Arc::new(move |ev| {
            if let Ok(mut g) = sink_events.lock() {
                g.push(ev);
            }
        });
        (sink, events)
    }

    #[test]
    fn camera_start_error_messages_distinguish_reasons() {
        let busy = i18n::camera_start_error(Lang::Zh, &CameraError::Busy { context: "x".into(), hresult: 0x800705AA });
        assert!(busy.contains("占用"), "{busy}");
        let denied =
            i18n::camera_start_error(Lang::Zh, &CameraError::AccessDenied { context: "x".into(), hresult: 0x80070005 });
        assert!(denied.contains("隐私"), "{denied}");
        let fmt = i18n::camera_start_error(
            Lang::Zh,
            &CameraError::UnsupportedFormat { context: "x".into(), hresult: 0 },
        );
        assert!(fmt.contains("视频格式"), "{fmt}");
        let none = i18n::camera_start_error(Lang::Zh, &CameraError::NoCamera);
        assert!(none.contains("未检测到相机"), "{none}");
        let timeout = i18n::camera_start_error(Lang::Zh, &CameraError::Timeout { context: "x".into() });
        assert!(timeout.contains("没有响应"), "{timeout}");
        for msg in [&busy, &denied, &fmt, &none, &timeout] {
            assert!(!msg.contains('\n'), "user-facing message must be one line: {msg}");
        }
        // English messages, no Chinese text, one line each.
        for e in [
            CameraError::NoCamera,
            CameraError::Busy { context: "x".into(), hresult: 0x800705AA },
            CameraError::AccessDenied { context: "x".into(), hresult: 0x80070005 },
            CameraError::UnsupportedFormat { context: "x".into(), hresult: 0 },
            CameraError::DeviceLost { context: "x".into(), hresult: None },
            CameraError::Timeout { context: "x".into() },
            CameraError::Other { context: "x".into(), hresult: None, message: "x".into() },
        ] {
            let msg = i18n::camera_start_error(Lang::En, &e);
            assert!(!msg.contains('\n'), "one line: {msg}");
            assert!(!msg.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)), "English message: {msg}");
        }
        assert!(i18n::camera_start_error(Lang::En, &CameraError::Busy { context: "x".into(), hresult: 0 })
            .contains("in use by another application"));
    }

    #[test]
    fn engine_failure_messages_are_readable() {
        let load = i18n::engine_failure_message(Lang::Zh, "load model C:/secret/facenet.onnx failed");
        assert!(load.contains("识别组件加载失败"), "{load}");
        assert!(load.contains("检测已停止"), "{load}");
        let generic = i18n::engine_failure_message(Lang::Zh, "directshow sample grabber stopped");
        assert!(generic.contains("检测已停止"), "{generic}");
        assert!(!generic.contains("directshow"), "raw detail must not leak to the UI");
        assert!(!load.contains(".onnx"), "paths must not leak to the UI");
        // English variants keep the same classification and leak nothing.
        let en_load = i18n::engine_failure_message(Lang::En, "load model C:/secret/facenet.onnx failed");
        assert!(en_load.contains("recognition components") && en_load.contains("detection has stopped"), "{en_load}");
        assert!(!en_load.contains(".onnx"));
        let en_generic = i18n::engine_failure_message(Lang::En, "directshow sample grabber stopped");
        assert!(en_generic.contains("detection has stopped"), "{en_generic}");
        for m in [&en_load, &en_generic] {
            assert!(!m.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)), "English message: {m}");
        }
    }

    #[test]
    fn resume_only_after_an_active_session() {
        let profile = || ProfileRef { id: "p1".into(), name: "张三".into() };
        assert!(resume_after_quit_allowed(&EngineStatus::Monitoring {
            profile: profile(),
            mode: EngineMode::Scanning,
        }));
        assert!(resume_after_quit_allowed(&EngineStatus::CameraLost { profile: profile(), retrying: true }));
        assert!(!resume_after_quit_allowed(&EngineStatus::Paused {
            reason: "user".into(),
            profile: Some(profile()),
        }));
        assert!(!resume_after_quit_allowed(&EngineStatus::Stopped));
    }

    #[test]
    fn start_detection_reports_missing_runtime_or_model_before_monitoring() {
        let dir = temp_dir("preflight-missing");
        let id = dummy_profile(&dir);
        let (sink, events) = capture_sink();
        // No runtime / no models at all: readable error, no Monitoring, no session.
        let adapter = CoreBackendAdapter::new(dir.clone(), None, None, None, sink.clone(), None, None);
        let err = adapter.start_detection(&id).unwrap_err();
        assert!(err.contains("识别模型文件缺失"), "{err}");
        assert_eq!(adapter.engine_status(), EngineStatus::Stopped);
        assert_eq!(read_session(&dir), None);
        assert!(
            !events
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, BackendEvent::EngineStatus(EngineStatus::Monitoring { .. }))),
            "must not report Monitoring when the preflight fails"
        );
        // Runtime path present but missing.
        let (ort, det, rec) = match real_resources() {
            Some(r) => r,
            None => return,
        };
        let missing_ort = dir.join("missing-onnxruntime.dll");
        let (sink2, _) = capture_sink();
        let adapter = CoreBackendAdapter::new(
            dir.clone(),
            Some(missing_ort),
            Some(det.clone()),
            Some(rec.clone()),
            sink2,
            None,
            None,
        );
        let err = adapter.start_detection(&id).unwrap_err();
        assert!(err.contains("识别组件缺失"), "{err}");
        assert_eq!(adapter.engine_status(), EngineStatus::Stopped);
        // Corrupt ONNX model: fails in the preflight (FaceEngine::new), never enters Monitoring.
        let corrupt = dir.join("corrupt-detection.onnx");
        std::fs::write(&corrupt, b"not an onnx model").unwrap();
        let (sink3, events3) = capture_sink();
        let adapter = CoreBackendAdapter::new(
            dir.clone(),
            Some(ort),
            Some(corrupt),
            Some(rec),
            sink3,
            None,
            None,
        );
        let err = adapter.start_detection(&id).unwrap_err();
        assert!(err.contains("识别模型加载失败"), "{err}");
        assert_eq!(adapter.engine_status(), EngineStatus::Stopped);
        assert_eq!(read_session(&dir), None);
        assert!(!events3
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, BackendEvent::EngineStatus(EngineStatus::Monitoring { .. }))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn camera_preflight_reports_busy_without_monitoring() {
        let Some((ort, det, rec)) = real_resources() else { return; };
        let dir = temp_dir("camera-busy");
        let id = dummy_profile(&dir);
        let (sink, events) = capture_sink();
        let adapter = CoreBackendAdapter::new(
            dir.clone(),
            Some(ort),
            Some(det),
            Some(rec),
            sink,
            None,
            None,
        )
        .with_selftest_camera_error(Some(CameraError::Busy { context: "selftest".into(), hresult: 0x800705AA }));
        let err = adapter.start_detection(&id).unwrap_err();
        assert!(err.contains("占用"), "{err}");
        assert_eq!(adapter.engine_status(), EngineStatus::Stopped);
        assert_eq!(read_session(&dir), None);
        assert!(!events
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, BackendEvent::EngineStatus(EngineStatus::Monitoring { .. }))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_profile_with_invalid_stem_is_listed_and_reset() {
        let dir = temp_dir("corrupt-stem");
        let profiles = dir.join("profiles");
        std::fs::create_dir_all(&profiles).unwrap();
        let bad = profiles.join("Bad Name.bin");
        std::fs::write(&bad, b"not a dpapi blob").unwrap();
        let (sink, _) = capture_sink();
        let adapter = CoreBackendAdapter::new(dir.clone(), None, None, None, sink, None, None);
        let corrupt = adapter.corrupt_profiles();
        assert!(corrupt.iter().any(|c| c.id == "Bad Name"), "{corrupt:?}");
        adapter.delete_profile("Bad Name").unwrap();
        assert!(!bad.exists(), "corrupt file with invalid stem must be deleted");
        assert!(adapter.corrupt_profiles().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_profile_reset_rejects_path_traversal() {
        let dir = temp_dir("traversal");
        let profiles = dir.join("profiles");
        std::fs::create_dir_all(&profiles).unwrap();
        std::fs::write(dir.join("victim.bin"), b"keep").unwrap();
        for bad in ["../victim", "..\\victim", "a/b", "a\\b", "c:x", "..", ".", "", "a\0b"] {
            assert!(safe_corrupt_profile_path(&profiles, bad, Lang::Zh).is_err(), "accepted {bad:?}");
        }
        assert_eq!(
            safe_corrupt_profile_path(&profiles, "Bad Name", Lang::Zh).unwrap(),
            profiles.join("Bad Name.bin")
        );
        assert!(
            safe_corrupt_profile_path(&profiles, "../../victim", Lang::Zh).is_err(),
            "must not escape the profiles directory"
        );
        assert!(dir.join("victim.bin").exists(), "traversal target must stay untouched");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn engine_error_event_is_emitted_once_and_stops_the_session() {
        let dir = temp_dir("engine-error");
        let (sink, events) = capture_sink();
        let inner = Arc::new(Mutex::new(Inner {
            data_dir: dir.clone(),
            pending: HashMap::new(),
            engine: None,
            status: EngineStatus::Monitoring {
                profile: ProfileRef { id: "p1".into(), name: "张三".into() },
                mode: EngineMode::Scanning,
            },
            current_profile: Some(ProfileRef { id: "p1".into(), name: "张三".into() }),
            corrupt: Vec::new(),
            resume_profile_id: Some("p1".into()),
        }));
        let _ = write_session(&dir, Some("p1"));
        let failing = Arc::new(AtomicBool::new(false));
        let lang = Arc::new(AtomicU8::new(Lang::Zh.as_u8()));
        let err = CoreEvent::EngineError { detail: "load model C:/x.onnx failed".into() };
        handle_core_event(&inner, &sink, &failing, &lang, err);
        // The core retries per frame; the app must stop it once and only surface one error.
        handle_core_event(&inner, &sink, &failing, &lang, CoreEvent::EngineError { detail: "again".into() });
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let stopped = {
                let g = inner.lock().unwrap_or_else(|p| p.into_inner());
                g.status == EngineStatus::Stopped && g.current_profile.is_none() && g.resume_profile_id.is_none()
            };
            if stopped || Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let g = inner.lock().unwrap_or_else(|p| p.into_inner());
        assert_eq!(g.status, EngineStatus::Stopped);
        assert!(g.current_profile.is_none());
        assert!(g.resume_profile_id.is_none());
        drop(g);
        assert_eq!(read_session(&dir), None, "fatal error must clear the resume session");
        let captured = events.lock().unwrap();
        let errors: Vec<&String> = captured
            .iter()
            .filter_map(|e| match e {
                BackendEvent::EngineError(m) => Some(m),
                _ => None,
            })
            .collect();
        assert_eq!(errors.len(), 1, "only one error surface per failed session: {errors:?}");
        assert!(errors[0].contains("识别组件加载失败"), "{}", errors[0]);
        assert!(
            captured.iter().any(|e| matches!(e, BackendEvent::EngineStatus(EngineStatus::Stopped))),
            "the tray/UI must receive Stopped"
        );
        let logs: Vec<&String> = captured
            .iter()
            .filter_map(|e| match e {
                BackendEvent::Log(m) => Some(m),
                _ => None,
            })
            .collect();
        assert!(logs.iter().any(|l| l.starts_with("engine_error detail=")), "{logs:?}");
        assert!(!logs.iter().any(|l| l.contains("again")), "retry flood must be suppressed: {logs:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shutdown_only_keeps_session_for_active_detection() {
        let dir = temp_dir("shutdown-session");
        let (sink, _) = capture_sink();
        let adapter = CoreBackendAdapter::new(dir.clone(), None, None, None, sink, None, None);
        {
            let mut g = adapter.lock();
            g.status = EngineStatus::Paused {
                reason: "user".into(),
                profile: Some(ProfileRef { id: "p1".into(), name: "张三".into() }),
            };
            g.resume_profile_id = Some("p1".into());
        }
        let _ = write_session(&dir, Some("p1"));
        adapter.shutdown();
        assert_eq!(read_session(&dir), None, "quitting while paused must not auto-resume");
        assert_eq!(adapter.engine_status(), EngineStatus::Stopped);
        {
            let mut g = adapter.lock();
            g.status = EngineStatus::Monitoring {
                profile: ProfileRef { id: "p7".into(), name: "李四".into() },
                mode: EngineMode::Scanning,
            };
            g.resume_profile_id = Some("p7".into());
        }
        let _ = write_session(&dir, Some("p7"));
        adapter.shutdown();
        assert_eq!(read_session(&dir).as_deref(), Some("p7"), "active monitoring still resumes");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_roundtrip_maps_all_seven_timing_fields() {
        let shell = Settings {
            sound: false,
            sensitivity: Sensitivity::Strict,
            autostart: true,
            language: Language::System,
            leave_cooldown_secs: 12,
            confirm_window_ms: 750,
            scan_duration_secs: 4,
            active_exit_after_secs: 6,
            deep_idle_after_secs: 120,
            heartbeat_secs: 20,
            popup_auto_close_secs: 7,
        };
        let core = settings_to_core(&shell);
        assert_eq!(core.language, boss_core::LanguagePref::System);
        assert_eq!(core.leave_cooldown_secs, 12);
        assert_eq!(core.confirm_window_ms, 750);
        assert_eq!(core.scan_duration_secs, 4);
        assert_eq!(core.active_exit_after_secs, 6);
        assert_eq!(core.deep_idle_after_secs, 120);
        assert_eq!(core.heartbeat_secs, 20);
        assert_eq!(core.popup_auto_close_secs, 7);
        assert_eq!(settings_from_core(&core), shell);
        // The core's timing builders consume the same fields; thresholds stay at their defaults.
        let tuning = core.engine_tuning();
        assert_eq!(tuning.scan_duration_ms, 4000);
        assert_eq!(tuning.active_exit_after_ms, 6000);
        assert_eq!(tuning.deep_idle_enter_after_ms, 120000);
        assert_eq!(tuning.heartbeat_ms, 20000);
        let cfg = core.match_config();
        assert_eq!(cfg.leave_cooldown_ms, 12000);
        assert_eq!(cfg.confirm_window_ms, 750);
        assert_eq!(cfg.balanced, MatchConfig::default().balanced);
    }

    #[test]
    fn update_settings_rejects_invalid_timing_without_persisting_or_changing_memory() {
        let dir = temp_dir("settings-invalid");
        let (sink, _) = capture_sink();
        let adapter = CoreBackendAdapter::new(dir.clone(), None, None, None, sink, None, None);
        let before = adapter.get_settings();
        assert_eq!(before, Settings::default());
        // Out-of-range value (language Zh: the validation error follows the submitted language).
        let bad = Settings { language: Language::Zh, leave_cooldown_secs: 301, ..Settings::default() };
        let err = adapter.update_settings(bad).unwrap_err();
        assert!(err.contains("离开后重新布防"), "{err}");
        // Cross-field rule: deep_idle_after_secs >= active_exit_after_secs + 5.
        let bad2 = Settings { language: Language::Zh, active_exit_after_secs: 40, deep_idle_after_secs: 42, ..Settings::default() };
        let err = adapter.update_settings(bad2).unwrap_err();
        assert!(err.contains("进入深度休眠"), "{err}");
        // English submission -> English validation error, no Chinese text; still nothing persisted.
        let bad_en = Settings { language: Language::En, leave_cooldown_secs: 301, ..Settings::default() };
        let err = adapter.update_settings(bad_en).unwrap_err();
        assert!(err.contains("Re-arm cooldown must be between 5 and 300 (current 301)"), "{err}");
        assert!(!err.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)), "{err}");
        let bad_en2 = Settings { language: Language::En, active_exit_after_secs: 40, deep_idle_after_secs: 42, ..Settings::default() };
        let err = adapter.update_settings(bad_en2).unwrap_err();
        assert!(err.contains("at least 45 s") && !err.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)), "{err}");
        // Nothing was persisted or applied in memory.
        assert_eq!(adapter.get_settings(), before);
        assert!(!dir.join("settings.json").exists(), "invalid settings must not create settings.json");
        let store = SettingsStore::new(dir.clone());
        assert_eq!(store.load().unwrap(), CoreSettings::default());
        // A valid update is persisted (all fields) and returned.
        let good = Settings {
            sound: false,
            sensitivity: Sensitivity::Lenient,
            autostart: false,
            language: Language::System,
            leave_cooldown_secs: 15,
            confirm_window_ms: 800,
            scan_duration_secs: 2,
            active_exit_after_secs: 4,
            deep_idle_after_secs: 60,
            heartbeat_secs: 10,
            popup_auto_close_secs: 5,
        };
        let saved = adapter.update_settings(good.clone()).unwrap();
        assert_eq!(saved, good);
        assert_eq!(store.load().unwrap().language, boss_core::LanguagePref::System);
        assert_eq!(adapter.get_settings(), good);
        let stored = store.load().unwrap();
        assert_eq!(stored.leave_cooldown_secs, 15);
        assert_eq!(stored.confirm_window_ms, 800);
        assert_eq!(stored.scan_duration_secs, 2);
        assert_eq!(stored.active_exit_after_secs, 4);
        assert_eq!(stored.deep_idle_after_secs, 60);
        assert_eq!(stored.heartbeat_secs, 10);
        assert_eq!(stored.popup_auto_close_secs, 5);
        assert_eq!(stored.sensitivity, CoreSensitivity::Loose);
        // A freshly constructed adapter reads the persisted timing fields back.
        let (sink2, _) = capture_sink();
        let adapter2 = CoreBackendAdapter::new(dir.clone(), None, None, None, sink2, None, None);
        assert_eq!(adapter2.get_settings(), good);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn update_settings_persists_language_and_cached_lang_drives_messages() {
        let dir = temp_dir("settings-language");
        let (sink, events) = capture_sink();
        let adapter = CoreBackendAdapter::new(dir.clone(), None, None, None, sink, None, None);
        let store = SettingsStore::new(dir.clone());
        // Default (no settings.json): System resolves against the OS language.
        assert_eq!(adapter.get_settings().language, Language::System);
        let system = i18n::system_language();
        assert_eq!(adapter.lang(), system, "fresh adapter follows the system language for System");

        // Explicit zh: persisted to the core Settings (language pref) and cached immediately.
        let zh = Settings { language: Language::Zh, ..Settings::default() };
        let saved = adapter.update_settings(zh.clone()).unwrap();
        assert_eq!(saved, zh);
        assert_eq!(adapter.get_settings().language, Language::Zh);
        assert_eq!(adapter.lang(), Lang::Zh);
        assert_eq!(store.load().unwrap().language, boss_core::LanguagePref::Zh);
        let err = adapter.pause_detection().unwrap_err();
        assert!(err.contains("当前没有正在进行的检测"), "{err}");

        // Explicit en: persisted, cached, and command errors switch to English.
        let en = Settings { language: Language::En, ..Settings::default() };
        let saved = adapter.update_settings(en.clone()).unwrap();
        assert_eq!(saved, en);
        assert_eq!(adapter.lang(), Lang::En);
        assert_eq!(store.load().unwrap().language, boss_core::LanguagePref::En);
        let err = adapter.pause_detection().unwrap_err();
        assert!(err.contains("No detection is currently running"), "{err}");
        assert!(!err.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)), "{err}");
        let err = adapter.resume_detection().unwrap_err();
        assert!(err.contains("No detection is currently paused"), "{err}");

        // Language changes never report engine status / restart anything.
        assert_eq!(adapter.engine_status(), EngineStatus::Stopped);
        assert!(!events.lock().unwrap().iter().any(|e| matches!(e, BackendEvent::EngineStatus(_))), "no status churn");

        // Back to System: resolves against the OS language again.
        let sys = Settings { language: Language::System, ..Settings::default() };
        adapter.update_settings(sys.clone()).unwrap();
        assert_eq!(adapter.get_settings().language, Language::System);
        assert_eq!(adapter.lang(), i18n::resolve(boss_core::LanguagePref::System, system));
        assert_eq!(store.load().unwrap().language, boss_core::LanguagePref::System);

        // A freshly constructed adapter reads the persisted language back (legacy file without a
        // language field loads as System; core load is lenient, shell command args are strict).
        let en = Settings { language: Language::En, ..Settings::default() };
        adapter.update_settings(en.clone()).unwrap();
        let (sink2, _) = capture_sink();
        let adapter2 = CoreBackendAdapter::new(dir.clone(), None, None, None, sink2, None, None);
        assert_eq!(adapter2.get_settings().language, Language::En);
        assert_eq!(adapter2.lang(), Lang::En);
        assert_eq!(adapter2.get_settings(), en);
        // Legacy settings.json without `language` -> Language::System, other fields kept.
        // (settings.json holds the CORE field names: sound_enabled / sensitivity.)
        std::fs::write(store.path(), br#"{"sound_enabled": false, "sensitivity": "strict"}"#).unwrap();
        let (sink3, _) = capture_sink();
        let adapter3 = CoreBackendAdapter::new(dir.clone(), None, None, None, sink3, None, None);
        assert_eq!(adapter3.get_settings().language, Language::System);
        assert!(!adapter3.get_settings().sound);
        assert_eq!(adapter3.get_settings().sensitivity, Sensitivity::Strict);
        // The shared cache handle is the same value the shell's AppState gets.
        let handle = adapter3.lang_handle();
        assert_eq!(Lang::from_u8(handle.load(Ordering::Relaxed)), adapter3.lang());
        adapter3.update_settings(Settings { language: Language::Zh, ..Settings::default() }).unwrap();
        assert_eq!(Lang::from_u8(handle.load(Ordering::Relaxed)), Lang::Zh, "shared cache updated");
        let _ = std::fs::remove_dir_all(&dir);
    }

}
