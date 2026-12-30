//! Engine adapter boundary between the Tauri shell and the detection core.
//!
//! The production backend is `crate::core_backend::CoreBackendAdapter`, which wraps
//! `crates/boss-core` (DirectShow camera, ONNX Runtime face pipeline, DPAPI profiles, detection
//! engine). The shell (commands, events, tray, popup, autostart) only depends on the
//! `CoreBackend` trait and the data shapes below, which match the frontend types in
//! `src/lib/types.ts`.

use crate::i18n::{self, Lang};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;

// ---------------------------------------------------------------------------
// Status / settings / profile / photo types (serialized to the React UI)
// ---------------------------------------------------------------------------

/// CameraStatus = Connected{name} | NoCamera | Busy | AccessDenied | Error.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CameraStatus {
    Connected { name: String },
    NoCamera,
    Busy,
    AccessDenied,
    Error { message: String },
}

impl CameraStatus {
    #[allow(dead_code)]
    pub fn is_connected(&self) -> bool {
        matches!(self, CameraStatus::Connected { .. })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProfileRef {
    pub id: String,
    pub name: String,
}

/// Runtime phase reported by the engine while monitoring. Core's `start_scan` is surfaced as
/// `scanning` (the name the UI and its tests use); the other modes mirror the core's names.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EngineMode {
    Scanning,
    Active,
    Idle,
    DeepIdle,
}

/// EngineStatus = Stopped | Monitoring{profile, mode} | Paused{reason, profile?} | CameraLost{profile, retrying}.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum EngineStatus {
    Stopped,
    Monitoring { profile: ProfileRef, mode: EngineMode },
    Paused {
        reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile: Option<ProfileRef>,
    },
    CameraLost { profile: ProfileRef, retrying: bool },
}

/// Sensitivity tier as exposed to the UI ("lenient" maps to the core's "loose").
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Sensitivity {
    Strict,
    Balanced,
    Lenient,
}

/// UI language value in the Tauri settings JSON: "system" | "zh" | "en".
///
/// Unlike `boss_core::LanguagePref` (lenient on load: unknown -> System), this shell-facing enum
/// uses serde's strict deserialization, so `update_settings` rejects an unknown `language` value
/// with a readable error instead of silently resetting the preference. A missing field still
/// defaults to `System` through the container-level `#[serde(default)]` on `Settings`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    System,
    Zh,
    En,
}

impl Default for Language {
    fn default() -> Self {
        Language::System
    }
}

impl Language {
    /// Map to the core preference persisted in settings.json.
    pub fn to_core(self) -> boss_core::LanguagePref {
        match self {
            Language::System => boss_core::LanguagePref::System,
            Language::Zh => boss_core::LanguagePref::Zh,
            Language::En => boss_core::LanguagePref::En,
        }
    }

    /// Map from the core preference loaded from settings.json.
    pub fn from_core(pref: boss_core::LanguagePref) -> Self {
        match pref {
            boss_core::LanguagePref::System => Language::System,
            boss_core::LanguagePref::Zh => Language::Zh,
            boss_core::LanguagePref::En => Language::En,
        }
    }
}

/// Settings persisted by the core's SettingsStore; autostart is applied by the shell.
/// The seven timing fields mirror the core's `Settings` and keep the same defaults; the
/// UI range for each one is enforced by [`validate_settings`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub sound: bool,
    pub sensitivity: Sensitivity,
    pub autostart: bool,
    /// UI language preference: "system" (follow OS/UI, default) | "zh" | "en".
    pub language: Language,
    /// Re-arm cooldown after the target leaves, seconds (5-300, default 30).
    pub leave_cooldown_secs: u32,
    /// Confirmation window for the 2-hit rule, milliseconds (300-3000, default 1000).
    pub confirm_window_ms: u32,
    /// Initial scan duration after start/resume/camera recovery, seconds (1-30, default 5).
    pub scan_duration_secs: u32,
    /// Active -> Idle delay after the last motion/face, seconds (1-60, default 3).
    pub active_exit_after_secs: u32,
    /// Idle -> DeepIdle delay, seconds (30-3600, default 300); must be >= active_exit + 5.
    pub deep_idle_after_secs: u32,
    /// Idle heartbeat single-frame interval, seconds (5-180, default 45).
    pub heartbeat_secs: u32,
    /// Alert popup auto-close delay, seconds (3-60, default 10); takes effect on the next popup.
    pub popup_auto_close_secs: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            sound: true,
            sensitivity: Sensitivity::Balanced,
            autostart: false,
            language: Language::System,
            leave_cooldown_secs: 30,
            confirm_window_ms: 1000,
            scan_duration_secs: 5,
            active_exit_after_secs: 3,
            deep_idle_after_secs: 300,
            heartbeat_secs: 45,
            popup_auto_close_secs: 10,
        }
    }
}

/// Inclusive (min, max) range of every timing setting (mirrors the user guide and the UI).
pub const TIMING_RANGES: [(&str, &str, u32, u32, u32); 7] = [
    ("leave_cooldown_secs", "Re-arm cooldown", 5, 300, 30),
    ("confirm_window_ms", "Confirmation window", 300, 3000, 1000),
    ("scan_duration_secs", "Startup scan duration", 1, 30, 5),
    ("active_exit_after_secs", "Active-to-idle delay", 1, 60, 3),
    ("deep_idle_after_secs", "Deep idle delay", 30, 3600, 300),
    ("heartbeat_secs", "Idle heartbeat interval", 5, 180, 45),
    ("popup_auto_close_secs", "Alert popup auto-close delay", 3, 60, 10),
];

/// Minimum gap between active_exit_after_secs and deep_idle_after_secs.
pub const DEEP_IDLE_MIN_GAP_SECS: u32 = 5;

/// Validate every timing field against its documented range plus the cross-field rule
/// `deep_idle_after_secs >= active_exit_after_secs + 5`. Returns a readable error in `lang` on the
/// first problem; nothing is persisted or applied when this fails. Errors are localized in `lang`.
pub fn validate_settings(s: &Settings, lang: Lang) -> Result<(), String> {
    for (key, _name, min, max, _default) in TIMING_RANGES {
        let value = match key {
            "leave_cooldown_secs" => s.leave_cooldown_secs,
            "confirm_window_ms" => s.confirm_window_ms,
            "scan_duration_secs" => s.scan_duration_secs,
            "active_exit_after_secs" => s.active_exit_after_secs,
            "deep_idle_after_secs" => s.deep_idle_after_secs,
            "heartbeat_secs" => s.heartbeat_secs,
            _ => s.popup_auto_close_secs,
        };
        if value < min || value > max {
            return Err(i18n::settings_range_error(lang, key, min, max, value));
        }
    }
    let min_deep = s.active_exit_after_secs.saturating_add(DEEP_IDLE_MIN_GAP_SECS);
    if s.deep_idle_after_secs < min_deep {
        return Err(i18n::settings_gap_error(
            lang,
            DEEP_IDLE_MIN_GAP_SECS,
            s.deep_idle_after_secs,
            s.active_exit_after_secs,
            min_deep,
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProfileSummary {
    pub id: String,
    pub name: String,
    pub feature_count: usize,
    pub photo_count: usize,
    pub created_at: String,
    pub updated_at: String,
    /// 112x112 thumbnail as a JPEG data URL (None if the profile has none).
    pub thumbnail: Option<String>,
}

/// A profile file that could not be decrypted/parsed; the UI offers "重置档案" (delete).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CorruptProfileInfo {
    pub id: String,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PhotoStatus {
    Ok,
    NoFace,
    MultipleFaces,
    InvalidFormat,
    TooLarge,
    ReadError,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum QualityLevel {
    Good,
    Warn,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PhotoQuality {
    pub level: QualityLevel,
    pub issues: Vec<String>,
}

/// Per-photo analysis returned by add_photos.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PhotoAnalysis {
    pub id: String,
    pub file_name: String,
    pub path: String,
    pub status: PhotoStatus,
    pub message: Option<String>,
    /// Downscaled preview of the original photo (JPEG data URL).
    pub preview_data_url: Option<String>,
    /// 112x112 aligned face crop (JPEG data URL).
    pub crop_data_url: Option<String>,
    pub quality: Option<PhotoQuality>,
    pub face_count: Option<u32>,
}

/// Payload of the alert-triggered event and of the native popup.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AlertInfo {
    pub profile_id: String,
    pub profile_name: String,
    /// Local wall-clock time, HH:MM:SS.
    pub time: String,
    pub similarity: Option<f32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppInfo {
    pub backend: String,
    pub version: String,
    pub data_dir: String,
}

/// Events the backend pushes into the shell (forwarded to the UI as Tauri events; also drive
/// the tray, the native popup and the sound).
#[derive(Debug, Clone)]
pub enum BackendEvent {
    CameraStatus(CameraStatus),
    EngineStatus(EngineStatus),
    Alert(AlertInfo),
    /// Fatal detection-session failure (e.g. model/ORT load failure): surfaced to the UI and
    /// tray as a readable message, not just a log line.
    EngineError(String),
    /// Safe diagnostic line (state/error only; never images, features or profile names).
    Log(String),
}

pub type EventSink = Arc<dyn Fn(BackendEvent) + Send + Sync>;
pub type CoreResult<T> = Result<T, String>;

// ---------------------------------------------------------------------------
// Adapter trait
// ---------------------------------------------------------------------------

/// One implementation is stored in AppState as `Arc<dyn CoreBackend>`.
/// All methods are synchronous; long-running work lives in the core's own threads and reaches the
/// shell through the EventSink passed at construction.
pub trait CoreBackend: Send + Sync + 'static {
    fn kind(&self) -> &'static str;

    /// Enumerate camera devices only (never opens the camera, LED stays off).
    fn get_camera_status(&self) -> CameraStatus;
    fn refresh_camera(&self) -> CameraStatus;
    /// Validate and analyse selected photo paths. Results stay pending until save_profile.
    fn add_photos(&self, paths: &[String]) -> CoreResult<Vec<PhotoAnalysis>>;
    /// Encrypt and persist a profile from pending photo ids. Validates the name (1-30 chars, unique).
    fn save_profile(&self, name: &str, photo_ids: &[String]) -> CoreResult<ProfileSummary>;
    fn list_profiles(&self) -> CoreResult<Vec<ProfileSummary>>;
    fn corrupt_profiles(&self) -> Vec<CorruptProfileInfo>;
    /// Deleting the profile that is being monitored stops detection first.
    fn delete_profile(&self, id: &str) -> CoreResult<()>;

    fn start_detection(&self, profile_id: &str) -> CoreResult<EngineStatus>;
    fn stop_detection(&self) -> CoreResult<EngineStatus>;
    fn pause_detection(&self) -> CoreResult<EngineStatus>;
    fn resume_detection(&self) -> CoreResult<EngineStatus>;
    fn engine_status(&self) -> EngineStatus;
    /// Called once at launch when the process was started with --autostart: resume the persisted
    /// in-progress detection if there is one.
    fn auto_resume(&self) -> CoreResult<Option<EngineStatus>> {
        Ok(None)
    }

    fn get_settings(&self) -> Settings;
    fn update_settings(&self, settings: Settings) -> CoreResult<Settings>;

    /// Stop capture / worker threads. The autostart session hint is intentionally kept.
    fn shutdown(&self);

    /// Self-test hook: switch the mocked self-test camera frame ("target" / "other").
    /// Only meaningful when the adapter was constructed with a self-test camera.
    fn selftest_switch_camera(&self, _variant: &str) -> CoreResult<()> {
        Err("self-test camera is not enabled".into())
    }
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

/// Data directory: BOSS_DETECTOR_DATA_DIR override, else %LOCALAPPDATA%/BossDetector.
pub fn resolve_data_dir() -> PathBuf {
    if let Some(v) = std::env::var_os("BOSS_DETECTOR_DATA_DIR") {
        if !v.is_empty() {
            return PathBuf::from(v);
        }
    }
    if let Some(base) = std::env::var_os("LOCALAPPDATA") {
        if !base.is_empty() {
            return PathBuf::from(base).join("BossDetector");
        }
    }
    std::env::temp_dir().join("BossDetector")
}

fn local_system_time(ms: u64) -> windows::Win32::Foundation::SYSTEMTIME {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    let secs = ms / 1000;
    let ft100: u64 = (secs + 11_644_473_600) * 10_000_000 + (ms % 1000) * 10_000;
    let ft = FILETIME { dwLowDateTime: (ft100 & 0xFFFF_FFFF) as u32, dwHighDateTime: (ft100 >> 32) as u32 };
    let mut utc = SYSTEMTIME {
        wYear: 0, wMonth: 0, wDayOfWeek: 0, wDay: 0, wHour: 0, wMinute: 0, wSecond: 0, wMilliseconds: 0,
    };
    unsafe {
        let _ = FileTimeToSystemTime(&ft, &mut utc);
    }
    let mut local = utc;
    unsafe {
        let _ = SystemTimeToTzSpecificLocalTime(None, &utc, &mut local);
    }
    local
}

/// Unix milliseconds -> local "YYYY-MM-DD HH:MM".
pub fn format_local_datetime(ms: u64) -> String {
    let t = local_system_time(ms);
    format!("{:04}-{:02}-{:02} {:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute)
}

/// Unix milliseconds -> local "HH:MM:SS".
pub fn format_local_hms(ms: u64) -> String {
    let t = local_system_time(ms);
    format!("{:02}:{:02}:{:02}", t.wHour, t.wMinute, t.wSecond)
}

/// Local wall-clock time now, as "HH:MM:SS".
pub fn now_hms() -> String {
    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!("{:02}:{:02}:{:02}", st.wHour, st.wMinute, st.wSecond)
}

/// Maximum characters kept from one log message (diagnostics stay readable and bounded).
pub const LOG_MESSAGE_MAX_CHARS: usize = 400;

/// Make an arbitrary string safe to write as a single log line: control characters (newlines,
/// tabs, escape sequences, NUL) become spaces, runs of whitespace collapse, and the result is
/// truncated to [LOG_MESSAGE_MAX_CHARS] characters. This prevents log injection via error
/// details, profile/file names or environment-controlled paths.
pub fn sanitize_log_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len().min(LOG_MESSAGE_MAX_CHARS + 8));
    let mut last_space = false;
    for ch in input.chars() {
        if out.chars().count() >= LOG_MESSAGE_MAX_CHARS {
            out.push('…');
            break;
        }
        let cleaned = if ch.is_control() { ' ' } else { ch };
        if cleaned == ' ' {
            if last_space {
                continue;
            }
            last_space = true;
        } else {
            last_space = false;
        }
        out.push(cleaned);
    }
    out.trim().to_string()
}

/// Minimal standard base64 encoder (data URLs for previews/thumbnails).
pub fn b64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((input.len() + 2) / 3 * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(n & 63) as usize] as char } else { '=' });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_known_values() {
        assert_eq!(b64_encode(b""), "");
        assert_eq!(b64_encode(b"f"), "Zg==");
        assert_eq!(b64_encode(b"fo"), "Zm8=");
        assert_eq!(b64_encode(b"foo"), "Zm9v");
        assert_eq!(b64_encode(b"hello world"), "aGVsbG8gd29ybGQ=");
    }

    #[test]
    fn status_shapes_match_ui_contract() {
        let v = serde_json::to_value(CameraStatus::Connected { name: "BRIO".into() }).unwrap();
        assert_eq!(v["state"], "connected");
        assert_eq!(v["name"], "BRIO");
        assert_eq!(serde_json::to_value(CameraStatus::AccessDenied).unwrap()["state"], "access_denied");
        let m = EngineStatus::Monitoring {
            profile: ProfileRef { id: "p1".into(), name: "张伟".into() },
            mode: EngineMode::DeepIdle,
        };
        let v = serde_json::to_value(&m).unwrap();
        assert_eq!(v["state"], "monitoring");
        assert_eq!(v["mode"], "deep_idle");
        assert_eq!(v["profile"]["name"], "张伟");
        let p = EngineStatus::Paused { reason: "user".into(), profile: None };
        assert_eq!(serde_json::to_value(&p).unwrap()["state"], "paused");
    }

    #[test]
    fn settings_defaults() {
        let s = Settings::default();
        assert!(s.sound);
        assert_eq!(s.sensitivity, Sensitivity::Balanced);
        assert!(!s.autostart);
        assert_eq!(s.leave_cooldown_secs, 30);
        assert_eq!(s.confirm_window_ms, 1000);
        assert_eq!(s.scan_duration_secs, 5);
        assert_eq!(s.active_exit_after_secs, 3);
        assert_eq!(s.deep_idle_after_secs, 300);
        assert_eq!(s.heartbeat_secs, 45);
        assert_eq!(s.popup_auto_close_secs, 10);
        // An older settings.json without the timing fields loads the defaults (serde default).
        let parsed: Settings = serde_json::from_str(r#"{"sound":false}"#).unwrap();
        assert!(!parsed.sound);
        assert_eq!(parsed.sensitivity, Sensitivity::Balanced);
        assert!(!parsed.autostart);
        assert_eq!(parsed.leave_cooldown_secs, 30);
        assert_eq!(parsed.popup_auto_close_secs, 10);
        // Timing fields round-trip with the snake_case names the core uses.
        let v = serde_json::to_value(Settings::default()).unwrap();
        for key in [
            "leave_cooldown_secs",
            "confirm_window_ms",
            "scan_duration_secs",
            "active_exit_after_secs",
            "deep_idle_after_secs",
            "heartbeat_secs",
            "popup_auto_close_secs",
        ] {
            assert!(v.get(key).is_some(), "missing {key} in {v}");
        }
        assert_eq!(v["leave_cooldown_secs"], 30);
        assert_eq!(v["confirm_window_ms"], 1000);
    }

    #[test]
    fn validate_settings_enforces_ranges_and_cross_field_rule() {
        // The documented timing table must stay consistent (min <= default <= max).
        for (key, _name, min, max, default) in TIMING_RANGES {
            assert!(min <= default && default <= max, "{key}: default {default} outside {min}–{max}");
        }
        let ok = Settings::default();
        assert!(validate_settings(&ok, Lang::Zh).is_ok());
        let min = Settings {
            leave_cooldown_secs: 5,
            confirm_window_ms: 300,
            scan_duration_secs: 1,
            active_exit_after_secs: 1,
            deep_idle_after_secs: 30,
            heartbeat_secs: 5,
            popup_auto_close_secs: 3,
            ..Settings::default()
        };
        assert!(validate_settings(&min, Lang::Zh).is_ok());
        let max = Settings {
            leave_cooldown_secs: 300,
            confirm_window_ms: 3000,
            scan_duration_secs: 30,
            active_exit_after_secs: 60,
            deep_idle_after_secs: 3600,
            heartbeat_secs: 180,
            popup_auto_close_secs: 60,
            ..Settings::default()
        };
        assert!(validate_settings(&max, Lang::Zh).is_ok());
        // Out-of-range values are rejected with a readable Chinese message.
        for (bad, needle) in [
            (Settings { leave_cooldown_secs: 4, ..Settings::default() }, "离开后重新布防"),
            (Settings { leave_cooldown_secs: 301, ..Settings::default() }, "离开后重新布防"),
            (Settings { confirm_window_ms: 299, ..Settings::default() }, "确认窗口"),
            (Settings { confirm_window_ms: 3001, ..Settings::default() }, "确认窗口"),
            (Settings { scan_duration_secs: 0, ..Settings::default() }, "启动扫描时长"),
            (Settings { scan_duration_secs: 31, ..Settings::default() }, "启动扫描时长"),
            (Settings { active_exit_after_secs: 0, ..Settings::default() }, "活跃转待机"),
            (Settings { active_exit_after_secs: 61, ..Settings::default() }, "活跃转待机"),
            (Settings { deep_idle_after_secs: 29, ..Settings::default() }, "进入深度休眠"),
            (Settings { deep_idle_after_secs: 3601, ..Settings::default() }, "进入深度休眠"),
            (Settings { heartbeat_secs: 4, ..Settings::default() }, "待机心跳检测间隔"),
            (Settings { heartbeat_secs: 181, ..Settings::default() }, "待机心跳检测间隔"),
            (Settings { popup_auto_close_secs: 2, ..Settings::default() }, "提醒弹窗自动关闭"),
            (Settings { popup_auto_close_secs: 61, ..Settings::default() }, "提醒弹窗自动关闭"),
        ] {
            let err = validate_settings(&bad, Lang::Zh).expect_err("out-of-range value must be rejected");
            assert!(err.contains(needle), "error {err:?} should mention {needle}");
        }
        // Cross-field rule: deep_idle_after_secs >= active_exit_after_secs + 5.
        let gap_ok = Settings { active_exit_after_secs: 10, deep_idle_after_secs: 30, ..Settings::default() };
        assert!(validate_settings(&Settings { active_exit_after_secs: 25, deep_idle_after_secs: 30, ..gap_ok.clone() }, Lang::Zh).is_ok());
        // Both values in range, but the deep-idle delay is less than active_exit + 5.
        let too_close = Settings { active_exit_after_secs: 40, deep_idle_after_secs: 30, ..Settings::default() };
        let err = validate_settings(&too_close, Lang::Zh).expect_err("deep idle must be >= active_exit + 5");
        assert!(err.contains("进入深度休眠") && err.contains("活跃转待机"), "{err}");
        let boundary = Settings { active_exit_after_secs: 40, deep_idle_after_secs: 45, ..Settings::default() };
        assert!(validate_settings(&boundary, Lang::Zh).is_ok(), "exactly +5 is allowed");
        let above = Settings { active_exit_after_secs: 40, deep_idle_after_secs: 46, ..Settings::default() };
        assert!(validate_settings(&above, Lang::Zh).is_ok());

        // The same errors are available in English for the English UI (no Chinese text).
        let en_has_cjk = |s: &str| s.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c));
        let bad = Settings { leave_cooldown_secs: 4, ..Settings::default() };
        let en = validate_settings(&bad, Lang::En).expect_err("out of range in English");
        assert!(en.contains("Re-arm cooldown must be between 5 and 300 (current 4)"), "{en}");
        assert!(!en_has_cjk(&en), "{en}");
        let bad = Settings { active_exit_after_secs: 40, deep_idle_after_secs: 30, ..Settings::default() };
        let en = validate_settings(&bad, Lang::En).expect_err("gap rule in English");
        assert!(en.contains("at least 45 s"), "{en}");
        assert!(!en_has_cjk(&en), "{en}");
        assert!(validate_settings(&Settings::default(), Lang::En).is_ok());
        assert!(validate_settings(&gap_ok, Lang::En).is_ok());

        // Language defaults to System and is serialized in lowercase; the shell-facing enum is
        // strict, so an unknown language value is rejected when update_settings deserializes its args.
        assert_eq!(Language::default(), Language::System);
        assert_eq!(Settings::default().language, Language::System);
        assert_eq!(serde_json::to_string(&Language::System).unwrap(), "\"system\"");
        assert_eq!(serde_json::to_string(&Language::Zh).unwrap(), "\"zh\"");
        assert_eq!(serde_json::to_string(&Language::En).unwrap(), "\"en\"");
        let v = serde_json::to_value(Settings::default()).unwrap();
        assert_eq!(v["language"], "system");
        for (text, lang) in [("system", Language::System), ("zh", Language::Zh), ("en", Language::En)] {
            let parsed: Settings = serde_json::from_str(&format!("{{\"language\":\"{text}\"}}")).unwrap();
            assert_eq!(parsed.language, lang);
        }
        // A missing language (older settings.json) loads as System and keeps the other fields.
        let legacy: Settings = serde_json::from_str(r#"{"sound":false,"sensitivity":"strict"}"#).unwrap();
        assert_eq!(legacy.language, Language::System);
        assert!(!legacy.sound);
        assert_eq!(legacy.sensitivity, Sensitivity::Strict);
        // Unknown values are rejected by the shell (core settings.json loading stays lenient).
        for bad in ["{\"language\":\"fr\"}", "{\"language\":\"\"}", "{\"language\":null}", "{\"language\":1}"] {
            let err = serde_json::from_str::<Settings>(bad).expect_err("unknown language must be rejected");
            let msg = err.to_string();
            assert!(!msg.is_empty(), "readable error expected for {bad}: {msg}");
        }
        let err = serde_json::from_str::<Settings>("{\"language\":\"fr\"}").unwrap_err().to_string();
        assert!(err.contains("unknown variant") && err.contains("fr"), "readable error: {err}");
        // Language maps 1:1 to the core preference and back.
        for lang in [Language::System, Language::Zh, Language::En] {
            assert_eq!(Language::from_core(lang.to_core()), lang);
        }
        assert_eq!(Language::Zh.to_core(), boss_core::LanguagePref::Zh);
        assert_eq!(Language::En.to_core(), boss_core::LanguagePref::En);
        assert_eq!(Language::System.to_core(), boss_core::LanguagePref::System);
    }

    #[test]
    fn log_sanitizer_strips_control_characters_and_bounds_length() {
        // Newlines / CR / tabs / NUL cannot forge extra log lines.
        let s = sanitize_log_text("engine_error line1\r\n[12:00:00] forged\u{0000}\tsecond   line");
        assert!(!s.contains('\n') && !s.contains('\r') && !s.contains('\t') && !s.contains('\u{0000}'));
        assert!(s.contains("line1"));
        assert!(s.contains("forged"));
        assert!(s.contains("second line"), "whitespace runs collapse: {s}");
        // Long details are truncated with an ellipsis and stay within the bound.
        let long = "x".repeat(10_000);
        let t = sanitize_log_text(&long);
        assert!(t.chars().count() <= LOG_MESSAGE_MAX_CHARS + 1);
        assert!(t.ends_with('…'));
        // Empty / whitespace-only input yields an empty string.
        assert_eq!(sanitize_log_text("   \r\n\t "), "");
    }

    #[test]
    fn time_formatting_is_local_wall_clock() {
        // 2026-12-29 12:00:00 UTC (independent of the local zone, the date stays within a day).
        let ms = 1_798_545_600_000u64;
        let dt = format_local_datetime(ms);
        assert_eq!(dt.len(), 16);
        assert!(dt.starts_with("2026-12-2"));
        let hms = format_local_hms(ms);
        assert_eq!(hms.len(), 8);
        assert_eq!(hms.as_bytes()[2], b':');
    }
}
