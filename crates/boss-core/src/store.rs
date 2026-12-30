//! Persistent storage: data directory, DPAPI (CurrentUser) encryption, atomic writes and the profile store.
//!
//! Layout under the data directory (default `%LOCALAPPDATA%\\BossDetector`, overridable with
//! `BOSS_DETECTOR_DATA_DIR` for tests):
//! - `profiles/<id>.bin`: DPAPI-encrypted JSON (`StoredProfile`), one file per profile;
//! - `settings.json`: plain JSON settings (no biometric data).
//!
//! Enrollment photos themselves are never written; only the embeddings and a 112x112 JPEG thumbnail are
//! stored, encrypted together with DPAPI under the current user.

use crate::config::{EngineTuning, MatchConfig, Sensitivity};
use crate::error::{CoreError, Result};
use crate::profile::{validate_profile_id, Profile};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN,
};
use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH};

/// Environment variable that overrides the data directory (used by tests and portable runs).
pub const DATA_DIR_ENV: &str = "BOSS_DETECTOR_DATA_DIR";
/// Sub-directory holding encrypted profiles.
pub const PROFILES_DIR: &str = "profiles";
/// File extension of encrypted profile files.
pub const PROFILE_EXT: &str = "bin";

const DPAPI_ENTROPY: &[u8] = b"BossDetector-profile-v1";
const STORED_VERSION: u32 = 1;

/// Default data directory: `BOSS_DETECTOR_DATA_DIR` if set and non-empty, otherwise
/// `%LOCALAPPDATA%\\BossDetector`.
pub fn data_dir() -> Result<PathBuf> {
    if let Ok(v) = std::env::var(DATA_DIR_ENV) {
        let v = v.trim();
        if !v.is_empty() {
            return Ok(PathBuf::from(v));
        }
    }
    match std::env::var("LOCALAPPDATA") {
        Ok(base) if !base.trim().is_empty() => Ok(PathBuf::from(base).join("BossDetector")),
        _ => Err(CoreError::Io { context: "data_dir".into(), detail: "LOCALAPPDATA is not set".into() }),
    }
}

fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

/// Atomically replace `path` with `bytes`: write a sibling temp file, flush it, then
/// `MoveFileExW(MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)`.
pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| CoreError::io(format!("create dir {}", parent.display()), e))?;
    }
    let file_name = path
        .file_name()
        .ok_or_else(|| CoreError::Io { context: "atomic_write".into(), detail: "path has no file name".into() })?
        .to_string_lossy()
        .to_string();
    let tmp = path.with_file_name(format!("{file_name}.tmp-{}", std::process::id()));
    let write = || -> Result<()> {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp).map_err(|e| CoreError::io(format!("create {}", tmp.display()), e))?;
        f.write_all(bytes).map_err(|e| CoreError::io(format!("write {}", tmp.display()), e))?;
        f.sync_all().map_err(|e| CoreError::io(format!("sync {}", tmp.display()), e))?;
        Ok(())
    };
    write()?;
    let from = wide(&tmp);
    let to = wide(path);
    let res = unsafe {
        MoveFileExW(
            PCWSTR(from.as_ptr()),
            PCWSTR(to.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if let Err(e) = res {
        let _ = std::fs::remove_file(&tmp);
        return Err(CoreError::Io {
            context: format!("atomic replace {}", path.display()),
            detail: format!("MoveFileExW: {}", e.message()),
        });
    }
    Ok(())
}

/// Encrypt `plain` with Windows DPAPI under the current user (with an app-specific entropy value).
pub fn dpapi_protect(plain: &[u8]) -> Result<Vec<u8>> {
    let in_blob = CRYPT_INTEGER_BLOB { cbData: plain.len() as u32, pbData: plain.as_ptr() as *mut u8 };
    let ent_blob = CRYPT_INTEGER_BLOB { cbData: DPAPI_ENTROPY.len() as u32, pbData: DPAPI_ENTROPY.as_ptr() as *mut u8 };
    let desc: Vec<u16> = "BossDetector profile\0".encode_utf16().collect();
    let mut out = CRYPT_INTEGER_BLOB::default();
    let res = unsafe {
        CryptProtectData(&in_blob, PCWSTR(desc.as_ptr()), Some(&ent_blob), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)
    };
    if let Err(e) = res {
        return Err(CoreError::Encryption { detail: format!("CryptProtectData: {}", e.message()) });
    }
    let data = if out.pbData.is_null() || out.cbData == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec() }
    };
    unsafe {
        LocalFree(Some(HLOCAL(out.pbData as *mut core::ffi::c_void)));
    }
    Ok(data)
}

/// Decrypt a DPAPI blob produced by [`dpapi_protect`] for the current user.
pub fn dpapi_unprotect(blob: &[u8]) -> Result<Vec<u8>> {
    let in_blob = CRYPT_INTEGER_BLOB { cbData: blob.len() as u32, pbData: blob.as_ptr() as *mut u8 };
    let ent_blob = CRYPT_INTEGER_BLOB { cbData: DPAPI_ENTROPY.len() as u32, pbData: DPAPI_ENTROPY.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB::default();
    let res = unsafe {
        CryptUnprotectData(&in_blob, None, Some(&ent_blob), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)
    };
    if let Err(e) = res {
        return Err(CoreError::Encryption { detail: format!("CryptUnprotectData: {}", e.message()) });
    }
    let data = if out.pbData.is_null() || out.cbData == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec() }
    };
    unsafe {
        LocalFree(Some(HLOCAL(out.pbData as *mut core::ffi::c_void)));
    }
    Ok(data)
}

/// On-disk JSON wrapper for a profile (before DPAPI encryption).
#[derive(Debug, Serialize, Deserialize)]
struct StoredProfile {
    version: u32,
    profile: Profile,
}

/// Summary of a readable profile for list views.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProfileSummary {
    /// Profile id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Creation time (Unix ms).
    pub created_at_ms: u64,
    /// Last modification time (Unix ms).
    pub updated_at_ms: u64,
    /// Number of embeddings.
    pub photo_count: usize,
    /// 112x112 JPEG thumbnail, if present.
    pub thumbnail_jpeg: Option<Vec<u8>>,
}

/// A profile file that could not be decrypted or parsed; the UI can offer deleting/resetting it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CorruptProfile {
    /// File stem (likely profile id).
    pub id: String,
    /// Safe-to-show error detail.
    pub detail: String,
}

/// Result of listing profiles: readable ones plus corrupt files (never fails because of one bad file).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProfileList {
    /// Readable profiles, sorted by name.
    pub profiles: Vec<ProfileSummary>,
    /// Files that could not be read/decrypted/parsed.
    pub corrupt: Vec<CorruptProfile>,
}

/// File-backed store of encrypted profiles under a data directory.
#[derive(Debug, Clone)]
pub struct ProfileStore {
    dir: PathBuf,
}

impl ProfileStore {
    /// Store under `dir` (the directory that also holds `settings.json`).
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }
    /// Store under the default data directory (honours `BOSS_DETECTOR_DATA_DIR`).
    pub fn open_default() -> Result<Self> {
        Ok(Self::new(data_dir()?))
    }
    /// Root data directory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }
    /// Directory holding the encrypted per-profile files.
    pub fn profiles_dir(&self) -> PathBuf {
        self.dir.join(PROFILES_DIR)
    }
    /// Path of one profile file (validates the id).
    pub fn profile_path(&self, id: &str) -> Result<PathBuf> {
        validate_profile_id(id)?;
        Ok(self.profiles_dir().join(format!("{id}.{PROFILE_EXT}")))
    }

    /// Encrypt and atomically write a profile.
    pub fn save(&self, profile: &Profile) -> Result<()> {
        let path = self.profile_path(&profile.id)?;
        let stored = StoredProfile { version: STORED_VERSION, profile: profile.clone() };
        let json = serde_json::to_vec(&stored)
            .map_err(|e| CoreError::Io { context: "serialize profile".into(), detail: e.to_string() })?;
        let blob = dpapi_protect(&json)?;
        atomic_write(&path, &blob)
    }

    /// Load and decrypt one profile. Missing files yield [`CoreError::ProfileNotFound`]; damaged files
    /// (bad DPAPI blob or JSON) yield [`CoreError::CorruptProfile`].
    pub fn load(&self, id: &str) -> Result<Profile> {
        let path = self.profile_path(id)?;
        let blob = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(CoreError::ProfileNotFound { id: id.to_string() })
            }
            Err(e) => return Err(CoreError::io(format!("read {}", path.display()), e)),
        };
        let plain = dpapi_unprotect(&blob)
            .map_err(|e| CoreError::CorruptProfile { id: id.to_string(), detail: e.to_string() })?;
        let stored: StoredProfile = serde_json::from_slice(&plain)
            .map_err(|e| CoreError::CorruptProfile { id: id.to_string(), detail: format!("parse: {e}") })?;
        if stored.version != STORED_VERSION {
            return Err(CoreError::CorruptProfile {
                id: id.to_string(),
                detail: format!("unsupported profile format version {}", stored.version),
            });
        }
        Ok(stored.profile)
    }

    /// List readable profiles plus corrupt files; sorted by name. A corrupt file never fails the listing.
    pub fn list(&self) -> ProfileList {
        let mut out = ProfileList::default();
        let dir = self.profiles_dir();
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) => return out,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            if path.extension().and_then(|s| s.to_str()).map(|s| !s.eq_ignore_ascii_case(PROFILE_EXT)).unwrap_or(true) {
                continue;
            }
            let id = match path.file_stem().and_then(|s| s.to_str()) {
                Some(s) => s.to_string(),
                None => continue,
            };
            match self.load(&id) {
                Ok(p) => out.profiles.push(ProfileSummary {
                    id: p.id,
                    name: p.name,
                    created_at_ms: p.created_at_ms,
                    updated_at_ms: p.updated_at_ms,
                    photo_count: p.embeddings.len(),
                    thumbnail_jpeg: p.thumbnail_jpeg,
                }),
                Err(e) => out.corrupt.push(CorruptProfile { id, detail: e.to_string() }),
            }
        }
        out.profiles.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
        out.corrupt.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    /// Delete a profile file. Missing ids yield [`CoreError::ProfileNotFound`].
    pub fn delete(&self, id: &str) -> Result<()> {
        let path = self.profile_path(id)?;
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Err(CoreError::ProfileNotFound { id: id.to_string() })
            }
            Err(e) => Err(CoreError::io(format!("delete {}", path.display()), e)),
        }
    }

    /// True if another readable profile already uses this (trimmed) name.
    pub fn name_taken(&self, name: &str, except_id: Option<&str>) -> bool {
        let name = name.trim();
        self.list()
            .profiles
            .iter()
            .any(|p| p.name.trim() == name && Some(p.id.as_str()) != except_id)
    }

    /// Existing trimmed names (for [`crate::profile::validate_name`]).
    pub fn existing_names(&self) -> Vec<String> {
        self.list().profiles.into_iter().map(|p| p.name).collect()
    }
}

/// UI language preference persisted in `settings.json`.
///
/// Serialized as lowercase `"system"` / `"zh"` / `"en"`; the default is [`LanguagePref::System`]
/// (follow the OS / UI language). Deserialization is lenient: a missing field (container `#[serde(default)]`),
/// `null`, an unknown string (e.g. `"fr"`) or any other JSON type falls back to `System` instead of
/// failing the whole `settings.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LanguagePref {
    /// Follow the OS / UI language (default).
    System,
    /// Simplified Chinese.
    Zh,
    /// English.
    En,
}

impl Default for LanguagePref {
    fn default() -> Self {
        LanguagePref::System
    }
}

impl<'de> Deserialize<'de> for LanguagePref {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        // Parse via serde_json::Value so any JSON shape is accepted: a bad `language` value must never
        // make the whole settings.json unreadable.
        let value = serde_json::Value::deserialize(deserializer)?;
        Ok(match value {
            serde_json::Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
                "zh" => LanguagePref::Zh,
                "en" => LanguagePref::En,
                _ => LanguagePref::System,
            },
            _ => LanguagePref::System,
        })
    }
}

/// Settings stored in `settings.json` (plain JSON, no biometric data).
///
/// All fields are optional in the file (`#[serde(default)]`): an older `settings.json` that lacks newer
/// fields (timing, language) loads with the defaults below. Out-of-range timing values are clamped by
/// [`Settings::engine_tuning`] / [`Settings::match_config`] (the UI should also enforce the shown ranges).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Play the alert sound (default on).
    pub sound_enabled: bool,
    /// Matching sensitivity (default balanced).
    pub sensitivity: Sensitivity,
    /// Start with Windows (persisted only by the core; the Tauri layer registers the OS entry).
    pub autostart: bool,
    /// UI language preference (default `System` = follow the OS / UI language). Persisted only by the
    /// core; the Tauri shell picks the tray/popup/dialog/status language from it. Lenient: unknown or
    /// missing values load as `System`.
    #[serde(default)]
    pub language: LanguagePref,
    /// Re-arm cooldown after the target leaves, in seconds (UI range 5-300, default 30).
    pub leave_cooldown_secs: u32,
    /// Confirmation window for the 2-of-1s hit rule, in milliseconds (UI range 300-3000, default 1000).
    pub confirm_window_ms: u32,
    /// Initial scan duration after start/resume/camera recovery, in seconds (UI range 1-30, default 5).
    pub scan_duration_secs: u32,
    /// Active -> Idle delay after the last motion/face, in seconds (UI range 1-60, default 3).
    pub active_exit_after_secs: u32,
    /// Idle -> DeepIdle delay without motion, in seconds (UI range 30-3600, default 300; must be greater
    /// than `active_exit_after_secs`).
    pub deep_idle_after_secs: u32,
    /// Idle single-frame inference heartbeat interval, in seconds (UI range 5-180, default 45).
    pub heartbeat_secs: u32,
    /// Alert popup auto-close delay, in seconds (UI range 3-60, default 10). Persisted by the core only;
    /// the Tauri layer uses it for the popup.
    pub popup_auto_close_secs: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            sound_enabled: true,
            sensitivity: Sensitivity::Balanced,
            autostart: false,
            language: LanguagePref::System,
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

impl Settings {
    /// Build the engine timing from the settings: `EngineTuning::default()` with `scan_duration_ms`,
    /// `active_exit_after_ms`, `deep_idle_enter_after_ms` and `heartbeat_ms` replaced by the user's
    /// values (seconds x 1000). Every other tuning field (fps, det size, threads, reconnect back-off,
    /// DeepIdle unload) keeps its default. Values are clamped to the documented UI ranges and
    /// `deep_idle_enter_after_ms` is forced to be greater than `active_exit_after_ms` (by at least 1 s).
    pub fn engine_tuning(&self) -> EngineTuning {
        let mut t = EngineTuning::default();
        let scan = self.scan_duration_secs.clamp(1, 30) as u64;
        let active = self.active_exit_after_secs.clamp(1, 60) as u64;
        let mut deep = self.deep_idle_after_secs.clamp(30, 3600) as u64;
        if deep <= active {
            deep = active + 1;
        }
        let heartbeat = self.heartbeat_secs.clamp(5, 180) as u64;
        t.scan_duration_ms = scan * 1000;
        t.active_exit_after_ms = active * 1000;
        t.deep_idle_enter_after_ms = deep * 1000;
        t.heartbeat_ms = heartbeat * 1000;
        t
    }

    /// Build the match timing from the settings: `MatchConfig::default()` with `leave_cooldown_ms`
    /// (seconds x 1000, clamped to 5-300 s) and `confirm_window_ms` (clamped to 300-3000 ms) replaced.
    /// Thresholds (0.48 / 0.32 / 0.25 / 0.56), `confirm_hits = 2` and the other matching fields keep
    /// their defaults.
    pub fn match_config(&self) -> MatchConfig {
        let mut c = MatchConfig::default();
        let cooldown = self.leave_cooldown_secs.clamp(5, 300) as u64;
        let window = self.confirm_window_ms.clamp(300, 3000) as u64;
        c.leave_cooldown_ms = cooldown * 1000;
        c.confirm_window_ms = window;
        c
    }
}

/// File-backed settings store (`<data dir>/settings.json`).
#[derive(Debug, Clone)]
pub struct SettingsStore {
    dir: PathBuf,
}

impl SettingsStore {
    /// Store under `dir`.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }
    /// Store under the default data directory (honours `BOSS_DETECTOR_DATA_DIR`).
    pub fn open_default() -> Result<Self> {
        Ok(Self::new(data_dir()?))
    }
    /// Path of `settings.json`.
    pub fn path(&self) -> PathBuf {
        self.dir.join("settings.json")
    }
    /// Load settings; a missing file yields defaults, a damaged file yields [`CoreError::Settings`].
    pub fn load(&self) -> Result<Settings> {
        let path = self.path();
        match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| CoreError::Settings { detail: format!("parse {}: {e}", path.display()) }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Settings::default()),
            Err(e) => Err(CoreError::io(format!("read {}", path.display()), e)),
        }
    }
    /// Atomically persist settings.
    pub fn save(&self, settings: &Settings) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(settings)
            .map_err(|e| CoreError::Settings { detail: format!("serialize settings: {e}") })?;
        atomic_write(&self.path(), &bytes)
    }
}
