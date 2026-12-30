//! Boss Detector Tauri shell: tray residency, single instance, on-demand main window,
//! native Win32 alert popup + WAV, autostart (default off), and the command/event surface
//! consumed by the React UI. The detection backend is crates/boss-core, wired through
//! core_backend::CoreBackendAdapter behind adapter::CoreBackend.

mod adapter;
mod autostart;
mod core_backend;
mod dialogs;
mod i18n;
mod popup;

use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{
    AppHandle, Emitter, Manager, RunEvent, WebviewUrl, WebviewWindow, WebviewWindowBuilder, Wry,
};

use adapter::{
    AlertInfo, AppInfo, BackendEvent, CameraStatus, CoreBackend, CorruptProfileInfo, EngineStatus,
    EventSink, PhotoAnalysis, PhotoStatus, ProfileSummary, Settings,
};
use i18n::Lang;
use core_backend::CoreBackendAdapter;
use popup::PopupController;

const TRAY_ID: &str = "main-tray";
const ALERT_WAV: &str = "alert.wav";

// ---------------------------------------------------------------------------
// Logging and data dir (state + errors only; never images, features or profile names)
// ---------------------------------------------------------------------------

/// Log rotation: one active file of up to 1 MiB plus one backup (app.log.1).
const LOG_MAX_BYTES: u64 = 1024 * 1024;

fn data_dir() -> &'static PathBuf {
    static D: OnceLock<PathBuf> = OnceLock::new();
    D.get_or_init(adapter::resolve_data_dir)
}

fn log_path() -> &'static PathBuf {
    static P: OnceLock<PathBuf> = OnceLock::new();
    P.get_or_init(|| {
        std::env::var_os("BOSS_DETECTOR_LOG")
            .map(PathBuf::from)
            .unwrap_or_else(|| data_dir().join("app.log"))
    })
}

/// WebView2 user-data directory: explicit override, else <data dir>/webview2
/// (so BOSS_DETECTOR_DATA_DIR moves it too and tests never touch the default profile).
fn webview_data_dir() -> PathBuf {
    if let Some(v) = std::env::var_os("BOSS_DETECTOR_WEBVIEW_DATA_DIR") {
        if !v.is_empty() {
            return PathBuf::from(v);
        }
    }
    data_dir().join("webview2")
}

/// Append one formatted line to `path`, rotating to `<path>.1` once the active file would
/// exceed `max_bytes` (bounded growth, at most two files).
fn append_log(path: &std::path::Path, line: &str, max_bytes: u64) {
    let current = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if current > 0 && current + line.len() as u64 > max_bytes {
        let backup = PathBuf::from(format!("{}.1", path.display()));
        let _ = std::fs::remove_file(&backup);
        let _ = std::fs::rename(path, &backup);
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = file.write_all(line.as_bytes());
    }
}

fn log_line(msg: &str) {
    // Control characters are stripped (no forged log lines) and the length is bounded.
    // Callers never pass profile names or similarity scores.
    let line = format!("[{}] {}\n", adapter::now_hms(), adapter::sanitize_log_text(msg));
    let path = log_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    append_log(path, &line, LOG_MAX_BYTES);
}

/// Dev fallback for resources: only debug builds (uninstalled) or an explicit test switch may use
/// the repository's src-tauri/resources. Release builds trust only the installed resource dir /
/// resources next to the exe, so a broken installation surfaces the readable "model/runtime
/// missing" error instead of silently using workspace files.
fn dev_resources_fallback_allowed(debug_build: bool, env_override: bool) -> bool {
    debug_build || env_override
}

fn find_resource(app: &AppHandle, rel: &str) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(dir) = app.path().resource_dir() {
        candidates.push(dir.join("resources").join(rel));
        candidates.push(dir.join(rel));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            candidates.push(parent.join("resources").join(rel));
            candidates.push(parent.join(rel));
        }
    }
    let env_override = std::env::var("BOSS_DETECTOR_DEV_RESOURCES")
        .map(|v| v == "1")
        .unwrap_or(false);
    if dev_resources_fallback_allowed(cfg!(debug_assertions), env_override) {
        candidates.push(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("resources")
                .join(rel),
        );
    }
    candidates.into_iter().find(|p| p.is_file())
}

// ---------------------------------------------------------------------------
// App state
// ---------------------------------------------------------------------------

struct TrayHandles {
    show: MenuItem<Wry>,
    pause_resume: MenuItem<Wry>,
    stop: MenuItem<Wry>,
    quit: MenuItem<Wry>,
}

struct AppState {
    backend: Arc<dyn CoreBackend>,
    /// Cached effective UI language (`Lang::as_u8`), shared with the core backend adapter.
    /// Initialised at startup from settings + OS language and updated by `update_settings`.
    lang: Arc<AtomicU8>,
    popup: PopupController,
    wav: Option<PathBuf>,
    tray: Mutex<Option<TrayHandles>>,
    alert_count: AtomicU64,
    /// Last camera status reported by the backend (used to explain CameraLost in the tray).
    camera_status: Mutex<CameraStatus>,
    /// Last fatal engine error; shown in the UI/tray until cleared or the next start.
    engine_error: Mutex<Option<String>>,
}

impl AppState {
    /// Current effective UI language (read when a message/tray/popup is generated).
    fn lang(&self) -> Lang {
        Lang::from_u8(self.lang.load(Ordering::Relaxed))
    }
}

fn emit_ts<T: serde::Serialize + Clone>(app: &AppHandle, event: &str, payload: T) {
    if let Err(e) = app.emit(event, payload) {
        log_line(&format!("emit {event} failed: {e}"));
    }
}

fn update_tray(app: &AppHandle, status: &EngineStatus) {
    let state = app.state::<AppState>();
    let lang = state.lang();
    let texts = i18n::tray_menu_texts(lang, status);
    if let Ok(guard) = state.tray.lock() {
        if let Some(t) = guard.as_ref() {
            let _ = t.show.set_text(texts.show);
            let _ = t.quit.set_text(texts.quit);
            let _ = t.pause_resume.set_text(texts.pause_resume);
            let _ = t.pause_resume.set_enabled(texts.pause_resume_enabled);
            let _ = t.stop.set_text(texts.stop);
            let _ = t.stop.set_enabled(texts.stop_enabled);
        }
    }
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let camera = state
            .camera_status
            .lock()
            .map(|g| g.clone())
            .unwrap_or(CameraStatus::NoCamera);
        let error = state.engine_error.lock().ok().and_then(|g| g.clone());
        let tip = i18n::tray_tooltip(lang, status, &camera, error.is_some());
        let _ = tray.set_tooltip(Some(tip));
    }
}
fn show_alert_popup(app: &AppHandle, info: &AlertInfo) {
    let state = app.state::<AppState>();
    // The popup's auto-close delay comes from the persisted settings (3-60 s, default 10 s)
    // and takes effect from this show; a change applies to the next popup.
    let settings = state.backend.get_settings();
    let sound = settings.sound;
    let auto_close_secs = popup::effective_auto_close_secs(settings.popup_auto_close_secs);
    let wav = state.wav.clone();
    // The popup language is the effective language at show time; a later language change only
    // affects the next popup (an already visible popup is not re-rendered).
    let lang = state.lang();
    let ok = state.popup.show(popup::PopupRequest {
        name: info.profile_name.clone(),
        time: info.time.clone(),
        sound,
        wav,
        lang,
        auto_close_secs,
    });
    state.alert_count.fetch_add(1, Ordering::Relaxed);
    log_line(&format!("alert_popup shown={ok} sound={sound} auto_close={auto_close_secs}s"));
}

/// Single funnel for backend events: Tauri events (for the UI), tray state and the popup.
fn on_backend_event(app: &AppHandle, ev: BackendEvent) {
    match ev {
        BackendEvent::CameraStatus(status) => {
            log_line(&format!("camera_status {}", camera_label(&status)));
            if let Ok(mut g) = app.state::<AppState>().camera_status.lock() {
                *g = status.clone();
            }
            emit_ts(app, "camera-status-changed", status);
            // While reconnecting the camera status explains why; refresh the tray tooltip.
            let current = app.state::<AppState>().backend.engine_status();
            if matches!(current, EngineStatus::CameraLost { .. }) {
                update_tray(app, &current);
            }
        }
        BackendEvent::EngineStatus(status) => {
            log_line(&format!("engine_status {}", engine_label(&status)));
            if matches!(status, EngineStatus::Monitoring { .. }) {
                if let Ok(mut g) = app.state::<AppState>().engine_error.lock() {
                    *g = None;
                }
            }
            emit_ts(app, "engine-status-changed", status.clone());
            update_tray(app, &status);
        }
        BackendEvent::Alert(info) => {
            // The log records the profile id, never the target name (the popup shows the name).
            log_line(&format!("alert profile_id={} time={}", info.profile_id, info.time));
            emit_ts(app, "alert-triggered", info.clone());
            show_alert_popup(app, &info);
        }
        BackendEvent::EngineError(message) => {
            // Surfaced as a Tauri event + persistent state (get_engine_error) + tray tooltip.
            log_line(&format!("engine_failure msg={message}"));
            if let Ok(mut g) = app.state::<AppState>().engine_error.lock() {
                *g = Some(message.clone());
            }
            emit_ts(app, "engine-error", serde_json::json!({ "message": message }));
            let current = app.state::<AppState>().backend.engine_status();
            update_tray(app, &current);
        }
        BackendEvent::Log(msg) => log_line(&msg),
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

fn engine_label(status: &EngineStatus) -> String {
    match status {
        EngineStatus::Stopped => "stopped".into(),
        EngineStatus::Monitoring { profile, mode } => {
            format!("monitoring profile_id={} mode={mode:?}", profile.id)
        }
        EngineStatus::Paused { reason, .. } => format!("paused reason={reason}"),
        EngineStatus::CameraLost { profile, .. } => {
            format!("camera_lost profile_id={} retrying=true", profile.id)
        }
    }
}

// ---------------------------------------------------------------------------
// Window lifecycle: the main window is created on demand and destroyed when
// detection starts; the process and tray keep running.
// ---------------------------------------------------------------------------

fn ensure_main_window(app: &AppHandle) -> Result<WebviewWindow, String> {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        log_line("main_window_shown");
        return Ok(window);
    }
    let mut builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title("Boss Detector")
        .inner_size(1000.0, 760.0)
        .min_inner_size(840.0, 640.0)
        .data_directory(webview_data_dir())
        .center();
    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon).map_err(|e| format!("set window icon: {e}"))?;
    }
    let window = builder.build().map_err(|e| format!("create main window: {e}"))?;
    log_line("main_window_created");
    Ok(window)
}

fn request_main_window(app: &AppHandle) {
    let handle = app.clone();
    if let Err(e) = app.run_on_main_thread(move || {
        if let Err(e) = ensure_main_window(&handle) {
            log_line(&format!("ensure_main_window_error {e}"));
        }
    }) {
        log_line(&format!("run_on_main_thread_error {e}"));
    }
}

fn destroy_main_window(app: &AppHandle) -> Result<(), String> {
    match app.get_webview_window("main") {
        Some(window) => {
            window.destroy().map_err(|e| format!("destroy main window: {e}"))?;
            log_line("main_window_destroyed");
            Ok(())
        }
        None => Ok(()),
    }
}

/// Quit path shared by the tray menu and the quit_app command. Never blocks the caller:
/// the engine shutdown/join and popup quit run on a worker thread, the main thread is asked to
/// exit after a bounded wait (6 s), and a final safety net terminates the process if the runtime
/// cannot leave its loop (bounded even if a camera read is stuck; the core bounds its own shutdown too).
fn request_quit(app: &AppHandle) {
    let handle = app.clone();
    let _ = std::thread::Builder::new()
        .name("boss-quit".into())
        .spawn(move || {
            let backend = handle.state::<AppState>().backend.clone();
            let popup = handle.state::<AppState>().popup.clone();
            let (tx, rx) = std::sync::mpsc::channel::<()>();
            let _ = std::thread::Builder::new()
                .name("boss-shutdown".into())
                .spawn(move || {
                    backend.shutdown();
                    popup.quit();
                    let _ = tx.send(());
                });
            let clean = rx.recv_timeout(Duration::from_secs(6)).is_ok();
            log_line(if clean { "quit_requested" } else { "quit_requested_shutdown_timeout" });
            let main_handle = handle.clone();
            let _ = handle.run_on_main_thread(move || main_handle.exit(0));
            // Safety net: if the process cannot exit (stuck worker / main loop), terminate it.
            // The OS releases the camera and handles on exit.
            std::thread::sleep(Duration::from_millis(2500));
            log_line("quit_forced_exit");
            std::process::exit(0);
        });
}

// ---------------------------------------------------------------------------
// Tray
// ---------------------------------------------------------------------------

fn build_tray(app: &AppHandle) -> Result<(), String> {
    let lang = app.state::<AppState>().lang();
    let show = MenuItem::with_id(app, "show", i18n::tray_show(lang), true, None::<&str>)
        .map_err(|e| format!("menu item show: {e}"))?;
    let pause_resume = MenuItem::with_id(app, "pause_resume", i18n::tray_pause(lang), false, None::<&str>)
        .map_err(|e| format!("menu item pause_resume: {e}"))?;
    let stop = MenuItem::with_id(app, "stop", i18n::tray_stop(lang), false, None::<&str>)
        .map_err(|e| format!("menu item stop: {e}"))?;
    let quit = MenuItem::with_id(app, "quit", i18n::tray_quit(lang), true, None::<&str>)
        .map_err(|e| format!("menu item quit: {e}"))?;
    let sep = PredefinedMenuItem::separator(app).map_err(|e| format!("separator: {e}"))?;
    let menu = Menu::with_items(app, &[&show, &pause_resume, &stop, &sep, &quit])
        .map_err(|e| format!("menu: {e}"))?;

    let icon = app
        .default_window_icon()
        .cloned()
        .ok_or_else(|| "default window icon missing; check bundle.icon".to_string())?;

    TrayIconBuilder::with_id(TRAY_ID)
        .icon(icon)
        .tooltip(i18n::tray_tooltip(lang, &EngineStatus::Stopped, &CameraStatus::NoCamera, false))
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "show" => {
                log_line("tray_menu_show");
                request_main_window(app);
            }
            "pause_resume" => {
                let state = app.state::<AppState>();
                let result = match state.backend.engine_status() {
                    EngineStatus::Monitoring { .. } => {
                        log_line("tray_menu_pause");
                        state.backend.pause_detection()
                    }
                    EngineStatus::Paused { .. } => {
                        log_line("tray_menu_resume");
                        state.backend.resume_detection()
                    }
                    _ => Ok(state.backend.engine_status()),
                };
                if let Err(e) = result {
                    log_line(&format!("tray_pause_resume_error {e}"));
                }
            }
            "stop" => {
                let state = app.state::<AppState>();
                log_line("tray_menu_stop");
                if let Err(e) = state.backend.stop_detection() {
                    log_line(&format!("tray_stop_error {e}"));
                }
            }
            "quit" => {
                log_line("tray_menu_quit");
                request_quit(app);
            }
            other => log_line(&format!("tray_menu_unknown {other}")),
        })
        .on_tray_icon_event(|tray, event| match event {
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } => {
                log_line("tray_left_click");
                request_main_window(tray.app_handle());
            }
            TrayIconEvent::DoubleClick { button: MouseButton::Left, .. } => {
                log_line("tray_double_click");
                request_main_window(tray.app_handle());
            }
            _ => {}
        })
        .build(app)
        .map_err(|e| format!("tray build: {e}"))?;

    if let Ok(mut guard) = app.state::<AppState>().tray.lock() {
        *guard = Some(TrayHandles { show, pause_resume, stop, quit });
    }
    log_line("tray_ready");
    Ok(())
}

// ---------------------------------------------------------------------------
// Tauri commands (command surface + shell helpers)
// ---------------------------------------------------------------------------

/// Run blocking backend work on Tauri's blocking pool so the WebView, tray menu and native
/// popup are never blocked by model loading, DPAPI decryption, engine shutdown/join or camera
/// probing.
async fn on_blocking<T, F>(lang: Lang, f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| i18n::background_task_failed(lang, &e.to_string()))
}

#[tauri::command]
async fn get_camera_status(app: AppHandle) -> Result<CameraStatus, String> {
    let backend = app.state::<AppState>().backend.clone();
    let lang = app.state::<AppState>().lang();
    on_blocking(lang, move || backend.get_camera_status()).await
}

#[tauri::command]
async fn refresh_camera(app: AppHandle) -> Result<CameraStatus, String> {
    let backend = app.state::<AppState>().backend.clone();
    let lang = app.state::<AppState>().lang();
    let status = on_blocking(lang, move || backend.refresh_camera()).await?;
    log_line(&format!("refresh_camera {}", camera_label(&status)));
    Ok(status)
}

#[tauri::command]
async fn add_photos(app: AppHandle, paths: Vec<String>) -> Result<Vec<PhotoAnalysis>, String> {
    log_line(&format!("add_photos count={}", paths.len()));
    let backend = app.state::<AppState>().backend.clone();
    let lang = app.state::<AppState>().lang();
    on_blocking(lang, move || backend.add_photos(&paths)).await?
}

#[tauri::command]
async fn save_profile(
    app: AppHandle,
    name: String,
    photo_ids: Vec<String>,
) -> Result<ProfileSummary, String> {
    let backend = app.state::<AppState>().backend.clone();
    let lang = app.state::<AppState>().lang();
    let result = on_blocking(lang, move || backend.save_profile(&name, &photo_ids)).await?;
    if let Ok(profile) = &result {
        // Id and count only, never the profile name.
        log_line(&format!("profile_saved id={} photos={}", profile.id, profile.photo_count));
    }
    result
}

#[tauri::command]
async fn list_profiles(app: AppHandle) -> Result<Vec<ProfileSummary>, String> {
    let backend = app.state::<AppState>().backend.clone();
    let lang = app.state::<AppState>().lang();
    on_blocking(lang, move || backend.list_profiles()).await?
}

#[tauri::command]
async fn get_corrupt_profiles(app: AppHandle) -> Result<Vec<CorruptProfileInfo>, String> {
    let backend = app.state::<AppState>().backend.clone();
    let lang = app.state::<AppState>().lang();
    on_blocking(lang, move || backend.corrupt_profiles()).await
}

#[tauri::command]
async fn delete_profile(app: AppHandle, id: String) -> Result<(), String> {
    let backend = app.state::<AppState>().backend.clone();
    let log_id = id.clone();
    let lang = app.state::<AppState>().lang();
    let result = on_blocking(lang, move || backend.delete_profile(&id)).await?;
    if result.is_ok() {
        log_line(&format!("profile_deleted id={log_id}"));
    }
    result
}

#[tauri::command]
async fn start_detection(app: AppHandle, profile_id: String) -> Result<EngineStatus, String> {
    let backend = app.state::<AppState>().backend.clone();
    let pid = profile_id.clone();
    let lang = app.state::<AppState>().lang();
    let result = on_blocking(lang, move || backend.start_detection(&pid)).await?;
    match &result {
        Ok(_) => {
            log_line(&format!("start_detection requested profile_id={profile_id}"));
            // Entering detection destroys the main window (not hide); the tray keeps
            // running. Destroy shortly after replying so the invoke promise resolves in the UI.
            let handle = app.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(350));
                let inner = handle.clone();
                if let Err(e) = handle.run_on_main_thread(move || {
                    if let Err(e) = destroy_main_window(&inner) {
                        log_line(&format!("destroy_main_window_error {e}"));
                    }
                }) {
                    log_line(&format!("run_on_main_thread_error {e}"));
                }
            });
        }
        Err(e) => log_line(&format!("start_detection_failed {e}")),
    }
    result
}

#[tauri::command]
async fn stop_detection(app: AppHandle) -> Result<EngineStatus, String> {
    let backend = app.state::<AppState>().backend.clone();
    let lang = app.state::<AppState>().lang();
    on_blocking(lang, move || backend.stop_detection()).await?
}

#[tauri::command]
fn pause_detection(app: AppHandle) -> Result<EngineStatus, String> {
    app.state::<AppState>().backend.pause_detection()
}

#[tauri::command]
fn resume_detection(app: AppHandle) -> Result<EngineStatus, String> {
    app.state::<AppState>().backend.resume_detection()
}

#[tauri::command]
fn get_engine_status(app: AppHandle) -> EngineStatus {
    app.state::<AppState>().backend.engine_status()
}

/// Last fatal engine failure; the UI shows it until cleared or the next successful start.
#[tauri::command]
fn get_engine_error(app: AppHandle) -> Option<String> {
    app.state::<AppState>()
        .engine_error
        .lock()
        .ok()
        .and_then(|g| g.clone())
}

#[tauri::command]
fn clear_engine_error(app: AppHandle) {
    if let Ok(mut g) = app.state::<AppState>().engine_error.lock() {
        *g = None;
    }
    let status = app.state::<AppState>().backend.engine_status();
    update_tray(&app, &status);
}

#[tauri::command]
fn get_settings(app: AppHandle) -> Settings {
    app.state::<AppState>().backend.get_settings()
}

#[tauri::command]
async fn update_settings(app: AppHandle, settings: Settings) -> Result<Settings, String> {
    let backend = app.state::<AppState>().backend.clone();
    let previous = backend.get_settings();
    // Persist first; then apply the OS autostart entry. If the registry update fails, roll the
    // setting back so the settings file and the registry never disagree.
    let lang = app.state::<AppState>().lang();
    let saved = on_blocking(lang, {
        let backend = backend.clone();
        let next = settings.clone();
        move || backend.update_settings(next)
    })
    .await??;
    if previous.autostart != saved.autostart {
        if let Err(e) = autostart::apply(saved.autostart) {
            let backend = backend.clone();
            let prev = previous.clone();
            let _ = on_blocking(lang, move || backend.update_settings(prev)).await;
            return Err(i18n::err_autostart_update(lang, &e));
        }
        log_line(&format!("autostart_set enabled={}", saved.autostart));
    }
    // Update the cached effective language (System follows the OS UI language) and refresh all
    // tray texts/tooltip immediately. No engine or camera restart; popups/dialogs/errors generated
    // from now on read the new language.
    let effective = i18n::resolve(saved.language.to_core(), i18n::system_language());
    app.state::<AppState>().lang.store(effective.as_u8(), Ordering::SeqCst);
    let status = backend.engine_status();
    update_tray(&app, &status);
    log_line(&format!(
        "settings_updated sound={} sensitivity={:?} autostart={} language={:?} leave_cooldown_secs={} confirm_window_ms={} scan_duration_secs={} active_exit_after_secs={} deep_idle_after_secs={} heartbeat_secs={} popup_auto_close_secs={}",
        saved.sound,
        saved.sensitivity,
        saved.autostart,
        saved.language,
        saved.leave_cooldown_secs,
        saved.confirm_window_ms,
        saved.scan_duration_secs,
        saved.active_exit_after_secs,
        saved.deep_idle_after_secs,
        saved.heartbeat_secs,
        saved.popup_auto_close_secs
    ));
    Ok(saved)
}

/// OS UI language code ("zh" or "en") for the settings page ("Follow system" hint).
#[tauri::command]
fn get_system_language() -> String {
    i18n::system_language().code().to_string()
}
#[tauri::command]
fn get_app_info(app: AppHandle) -> AppInfo {
    let state = app.state::<AppState>();
    AppInfo {
        backend: state.backend.kind().to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        data_dir: data_dir().display().to_string(),
    }
}

#[tauri::command]
async fn pick_photos(app: AppHandle) -> Result<Vec<String>, String> {
    let lang = app.state::<AppState>().lang();
    let paths = dialogs::pick_photos(lang)?;
    log_line(&format!("pick_photos selected={}", paths.len()));
    Ok(paths)
}

#[tauri::command]
fn open_camera_privacy_settings(app: AppHandle) -> Result<(), String> {
    log_line("open_camera_privacy_settings");
    let lang = app.state::<AppState>().lang();
    dialogs::open_camera_privacy(lang)
}

#[tauri::command]
fn show_main(app: AppHandle) -> Result<(), String> {
    request_main_window(&app);
    Ok(())
}

#[tauri::command]
fn quit_app(app: AppHandle) {
    // Non-blocking: shutdown/join and the bounded exit run on background threads (request_quit).
    request_quit(&app);
}

// ---------------------------------------------------------------------------
// Headless self-test (--selftest --no-window). Requires BOSS_DETECTOR_DATA_DIR and
// BOSS_DETECTOR_SELFTEST_PHOTO (a single-face sample photo). Drives the real core through the
// same backend + event funnel as the UI, so learning, DPAPI storage, the engine state machine,
// the tray, the native popup and the sound are exercised without WebView2.
//
// Optional (test-only): BOSS_DETECTOR_TEST_CAMERA_IMAGE + BOSS_DETECTOR_TEST_CAMERA_OTHER_IMAGE
// replace the DirectShow camera with a still-frame camera so the alert path and the 30 s
// leave/re-arm cooldown can be verified end-to-end without a person in front of the lens.
// ---------------------------------------------------------------------------

fn spawn_selftest(app: AppHandle, quit_after: u64, has_test_camera: bool) {
    let spawned = std::thread::Builder::new()
        .name("selftest".into())
        .spawn(move || {
            let start = Instant::now();
            let wait_until = |secs: f32| {
                let target = Duration::from_secs_f32(secs);
                if let Some(rem) = target.checked_sub(start.elapsed()) {
                    std::thread::sleep(rem);
                }
            };
            let backend = app.state::<AppState>().backend.clone();
            let alerts = || app.state::<AppState>().alert_count.load(Ordering::Relaxed);
            log_line(&format!("selftest_start backend={} test_camera={has_test_camera}", backend.kind()));

            let photo = std::env::var("BOSS_DETECTOR_SELFTEST_PHOTO")
                .ok()
                .filter(|s| std::path::Path::new(s).is_file());
            let Some(photo) = photo else {
                log_line("selftest_refused: BOSS_DETECTOR_SELFTEST_PHOTO must point to a readable single-face photo");
                let state = app.state::<AppState>();
                state.backend.shutdown();
                state.popup.quit();
                app.exit(2);
                return;
            };

            wait_until(0.4);
            // Failure-injection runs must not depend on DirectShow; the camera
            // preflight itself is where the injected error is observed below.
            let skip_camera_probe = std::env::var("BOSS_DETECTOR_SELFTEST_FAIL_MODELS")
                .map(|v| v == "1")
                .unwrap_or(false)
                || std::env::var("BOSS_DETECTOR_SELFTEST_CAMERA_ERROR")
                    .map(|v| !v.is_empty())
                    .unwrap_or(false);
            if skip_camera_probe {
                log_line("selftest_camera skipped (failure-injection run)");
            } else {
                log_line(&format!("selftest_camera {}", camera_label(&backend.get_camera_status())));
            }
            log_line(&format!("selftest_settings {:?}", backend.get_settings()));

            // 1) Learn from a real photo (models + ORT), save encrypted profile, reject duplicate.
            let mut profile_id: Option<String> = None;
            match backend.add_photos(std::slice::from_ref(&photo)) {
                Ok(list) => {
                    let ok = list.iter().find(|p| p.status == PhotoStatus::Ok).cloned();
                    log_line(&format!(
                        "selftest_add_photos count={} ok={} statuses={:?} message={:?} quality={:?}",
                        list.len(),
                        ok.is_some(),
                        list.iter().map(|p| p.status).collect::<Vec<_>>(),
                        list.first().and_then(|p| p.message.clone()),
                        list.first().and_then(|p| p.quality.clone())
                    ));
                    if let Some(first) = ok {
                        match backend.save_profile("  自检目标  ", &[first.id.clone()]) {
                            Ok(p) => {
                                log_line(&format!(
                                    "selftest_save_profile ok id={} photos={}",
                                    p.id, p.photo_count
                                ));
                                profile_id = Some(p.id.clone());
                            }
                            Err(e) => log_line(&format!("selftest_save_profile err={e}")),
                        }
                    }
                }
                Err(e) => log_line(&format!("selftest_add_photos err={e}")),
            }
            match backend.add_photos(std::slice::from_ref(&photo)) {
                Ok(list) => {
                    if let Some(first) = list.iter().find(|p| p.status == PhotoStatus::Ok) {
                        let dup = backend.save_profile("自检目标", &[first.id.clone()]);
                        log_line(&format!("selftest_duplicate_name rejected={}", dup.is_err()));
                    }
                }
                Err(e) => log_line(&format!("selftest_dup_probe err={e}")),
            }
            // A second run against the same data directory (with BOSS_DETECTOR_SELFTEST_KEEP=1 on
            // the first run) proves that DPAPI-encrypted profiles are read back from disk after a
            // process restart: the save above is rejected as a duplicate and this profile is reused.
            if profile_id.is_none() {
                if let Ok(list) = backend.list_profiles() {
                    if let Some(existing) = list.iter().find(|p| p.name == "自检目标") {
                        log_line(&format!(
                            "selftest_reuse_existing_profile id={} photos={} (read back from disk after restart)",
                            existing.id, existing.photo_count
                        ));
                        profile_id = Some(existing.id.clone());
                    }
                }
            }
            log_line(&format!(
                "selftest_profiles count={} corrupt={}",
                backend.list_profiles().map(|p| p.len()).unwrap_or(0),
                backend.corrupt_profiles().len()
            ));

            wait_until(1.5);
            if let Some(id) = profile_id.clone() {
                match backend.start_detection(&id) {
                    Ok(st) => log_line(&format!("selftest_start_detection ok state={}", engine_label(&st))),
                    Err(e) => {
                        let err_state = app.state::<AppState>().engine_error.lock().ok().and_then(|g| g.clone());
                        log_line(&format!(
                            "selftest_start_detection err={e} engine_error_state={:?} engine_after={}",
                            err_state,
                            engine_label(&backend.engine_status())
                        ));
                    }
                }
            }

            if has_test_camera {
                // 2) Target in front of the (still-frame) camera: exactly one alert, popup on screen.
                wait_until(8.0);
                let (fg_before, ours_before) = popup::foreground_info();
                log_line(&format!(
                    "selftest_phase1 at_8s alerts={} engine={} popup_visible={} popup_os_visible={} popup_rect={:?}",
                    alerts(),
                    engine_label(&backend.engine_status()),
                    popup::is_visible(),
                    popup::is_window_visible(),
                    popup::window_rect()
                ));
                // Target leaves; 30 s leave cooldown must re-arm the matcher.
                match backend.selftest_switch_camera("other") {
                    Ok(()) => log_line("selftest_switch_camera other ok"),
                    Err(e) => log_line(&format!("selftest_switch_camera other err={e}")),
                }
                wait_until(39.0);
                log_line(&format!(
                    "selftest_phase2 at_39s alerts={} engine={} popup_visible={} popup_os_visible={} popup_rect={:?} (30s+ without target)",
                    alerts(),
                    engine_label(&backend.engine_status()),
                    popup::is_visible(),
                    popup::is_window_visible(),
                    popup::window_rect()
                ));
                // Target returns: must alert again (re-armed).
                match backend.selftest_switch_camera("target") {
                    Ok(()) => log_line("selftest_switch_camera target ok"),
                    Err(e) => log_line(&format!("selftest_switch_camera target err={e}")),
                }
                wait_until(42.5);
                let (fg_after, ours_after) = popup::foreground_info();
                log_line(&format!(
                    "selftest_phase3 at_42_5s alerts={} engine={} popup_visible={} popup_os_visible={} popup_rect={:?} foreground_before={:?} popup_was_foreground_before={} foreground_after={:?} popup_is_foreground_after={}",
                    alerts(),
                    engine_label(&backend.engine_status()),
                    popup::is_visible(),
                    popup::is_window_visible(),
                    popup::window_rect(),
                    fg_before,
                    ours_before,
                    fg_after,
                    ours_after
                ));
                // 3) Pause (camera closed) then resume (fresh StartScan + fresh match state).
                match backend.pause_detection() {
                    Ok(st) => log_line(&format!("selftest_pause ok state={}", engine_label(&st))),
                    Err(e) => log_line(&format!("selftest_pause err={e}")),
                }
                wait_until(43.3);
                log_line(&format!(
                    "selftest_paused at_43_3s engine={} camera_status={}",
                    engine_label(&backend.engine_status()),
                    camera_label(&backend.get_camera_status())
                ));
                match backend.resume_detection() {
                    Ok(st) => log_line(&format!("selftest_resume ok state={}", engine_label(&st))),
                    Err(e) => log_line(&format!("selftest_resume err={e}")),
                }
                wait_until(45.5);
                log_line(&format!(
                    "selftest_phase4 at_45_5s alerts={} engine={} popup_visible={} popup_os_visible={} popup_rect={:?} (resume resets match state)",
                    alerts(),
                    engine_label(&backend.engine_status()),
                    popup::is_visible(),
                    popup::is_window_visible(),
                    popup::window_rect()
                ));
            } else {
                // Real camera (or none): exercise start -> pause -> resume -> stop with the engine.
                wait_until(8.5);
                log_line(&format!(
                    "selftest_engine at_8_5s {} alerts={}",
                    engine_label(&backend.engine_status()),
                    alerts()
                ));
                match backend.pause_detection() {
                    Ok(st) => log_line(&format!("selftest_pause ok state={}", engine_label(&st))),
                    Err(e) => log_line(&format!("selftest_pause err={e}")),
                }
                wait_until(9.3);
                log_line(&format!(
                    "selftest_paused at_9_3s engine={}",
                    engine_label(&backend.engine_status())
                ));
                match backend.resume_detection() {
                    Ok(st) => log_line(&format!("selftest_resume ok state={}", engine_label(&st))),
                    Err(e) => log_line(&format!("selftest_resume err={e}")),
                }
                wait_until(12.5);
                log_line(&format!(
                    "selftest_engine at_12_5s {} alerts={}",
                    engine_label(&backend.engine_status()),
                    alerts()
                ));
            }

            // 4) Stop, delete the profile, exit.
            match backend.stop_detection() {
                Ok(st) => log_line(&format!("selftest_stop ok state={}", engine_label(&st))),
                Err(e) => log_line(&format!("selftest_stop err={e}")),
            }
            wait_until(if has_test_camera { 46.5 } else { 13.8 });
            log_line(&format!(
                "selftest_stopped engine={} alerts={}",
                engine_label(&backend.engine_status()),
                alerts()
            ));
            let keep_profile = std::env::var("BOSS_DETECTOR_SELFTEST_KEEP")
                .map(|v| v == "1")
                .unwrap_or(false);
            if keep_profile {
                log_line("selftest_keep_profile (BOSS_DETECTOR_SELFTEST_KEEP=1): profile left on disk");
            } else if let Some(id) = profile_id.clone() {
                match backend.delete_profile(&id) {
                    Ok(()) => log_line("selftest_delete_profile ok"),
                    Err(e) => log_line(&format!("selftest_delete_profile err={e}")),
                }
            }
            log_line(&format!(
                "selftest_after_delete profiles={} corrupt={} engine={}",
                backend.list_profiles().map(|p| p.len()).unwrap_or(0),
                backend.corrupt_profiles().len(),
                engine_label(&backend.engine_status())
            ));
            let engine_error = app.state::<AppState>().engine_error.lock().ok().and_then(|g| g.clone());
            log_line(&format!("selftest_engine_error {:?}", engine_error));
            let end = if has_test_camera { 47.5f32 } else { 15.0f32 };
            wait_until(end.max(quit_after as f32));
            let state = app.state::<AppState>();
            state.backend.shutdown();
            state.popup.quit();
            log_line("selftest_quit");
            app.exit(0);
        });
    if let Err(e) = spawned {
        log_line(&format!("selftest_spawn_error {e}"));
    }
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

pub fn run() {
    let args: Vec<String> = std::env::args().collect();
    let no_window = args.iter().any(|a| a == "--no-window");
    let autostart_launch = args.iter().any(|a| a == "--autostart");
    let selftest = args.iter().any(|a| a == "--selftest");
    let quit_after = args
        .iter()
        .find_map(|a| a.strip_prefix("--quit-after="))
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(20);

    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, argv, cwd| {
            log_line(&format!("single_instance_second argv={argv:?} cwd={cwd}"));
            request_main_window(app);
        }))
        .invoke_handler(tauri::generate_handler![
            get_camera_status,
            refresh_camera,
            add_photos,
            save_profile,
            list_profiles,
            get_corrupt_profiles,
            delete_profile,
            start_detection,
            stop_detection,
            pause_detection,
            resume_detection,
            get_engine_status,
            get_engine_error,
            clear_engine_error,
            get_settings,
            update_settings,
            get_system_language,
            get_app_info,
            pick_photos,
            open_camera_privacy_settings,
            show_main,
            quit_app
        ])
        .setup(move |app| {
            let handle = app.handle().clone();
            log_line("setup_begin");
            if selftest && std::env::var_os("BOSS_DETECTOR_DATA_DIR").is_none() {
                log_line("selftest_refused: BOSS_DETECTOR_DATA_DIR must be set");
                eprintln!("selftest requires BOSS_DETECTOR_DATA_DIR");
                std::process::exit(2);
            }
            log_line(&format!(
                "data_dir={} webview_data_dir={} backend=core version={}",
                data_dir().display(),
                webview_data_dir().display(),
                env!("CARGO_PKG_VERSION")
            ));

            let popup_handle = handle.clone();
            let popup = popup::spawn(
                move || {
                    log_line("popup_callback_open_main");
                    request_main_window(&popup_handle);
                },
                |msg| {
                    if msg.starts_with("popup_reset") {
                        // After a repeat trigger the OS window must still be visible at the
                        // same non-empty rectangle (IsWindowVisible + GetWindowRect, not just flags).
                        log_line(&format!(
                            "{} os_visible={} os_rect={:?}",
                            msg,
                            popup::is_window_visible(),
                            popup::window_rect()
                        ));
                    } else {
                        log_line(msg);
                    }
                },
            )
            .map_err(|e| {
                log_line(&format!("popup_thread_failed {e}"));
                e
            })?;

            let ort_dll = find_resource(&handle, "ort/onnxruntime.dll");
            let det_model = find_resource(&handle, "models/detection/model.onnx");
            let rec_model = find_resource(&handle, "models/recognition/model.onnx");
            log_line(&format!(
                "resources ort={} det={} rec={}",
                ort_dll.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "missing".into()),
                det_model.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "missing".into()),
                rec_model.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "missing".into())
            ));

            // Test-only still-frame camera, active only under --selftest.
            let test_camera_image = if selftest {
                std::env::var_os("BOSS_DETECTOR_TEST_CAMERA_IMAGE")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
            } else {
                None
            };
            let test_camera_other = if selftest {
                std::env::var_os("BOSS_DETECTOR_TEST_CAMERA_OTHER_IMAGE")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
            } else {
                None
            };
            let has_test_camera = test_camera_image.is_some();

            // Selftest-only failure simulation (never active outside --selftest):
            //  - BOSS_DETECTOR_SELFTEST_FAIL_MODELS=1: corrupt detection model file, so the
            //    preflight must reject the start before Monitoring / window destroy;
            //  - BOSS_DETECTOR_SELFTEST_CAMERA_ERROR=busy|access_denied|unsupported|no_camera:
            //    the camera preflight fails with that error (readable messages).
            let fail_models = selftest
                && std::env::var("BOSS_DETECTOR_SELFTEST_FAIL_MODELS").map(|v| v == "1").unwrap_or(false);
            let bad_start_model = if fail_models {
                let dir = data_dir().join("selftest");
                let _ = std::fs::create_dir_all(&dir);
                let bad = dir.join("corrupt_detection.onnx");
                let _ = std::fs::write(&bad, b"not-an-onnx-model");
                log_line(&format!("selftest_fail_models enabled bad_model={}", bad.display()));
                Some(bad)
            } else {
                None
            };
            let selftest_camera_error = if selftest {
                match std::env::var("BOSS_DETECTOR_SELFTEST_CAMERA_ERROR")
                    .unwrap_or_default()
                    .to_ascii_lowercase()
                    .as_str()
                {
                    "busy" => Some(boss_core::CameraError::Busy { context: "selftest".into(), hresult: 0x800705AA }),
                    "access_denied" => Some(boss_core::CameraError::AccessDenied { context: "selftest".into(), hresult: 0x80070005 }),
                    "unsupported" => Some(boss_core::CameraError::UnsupportedFormat { context: "selftest".into(), hresult: 0x80004005 }),
                    "no_camera" => Some(boss_core::CameraError::NoCamera),
                    _ => None,
                }
            } else {
                None
            };
            if let Some(err) = &selftest_camera_error {
                log_line(&format!("selftest_camera_error kind={}", err.kind()));
            }

            let sink_handle = handle.clone();
            let sink: EventSink = Arc::new(move |ev| on_backend_event(&sink_handle, ev));
            let adapter = CoreBackendAdapter::new(
                data_dir().clone(),
                ort_dll,
                det_model,
                rec_model,
                sink,
                test_camera_image,
                test_camera_other,
            )
            .with_selftest_camera_error(selftest_camera_error)
            .with_selftest_bad_det_model(bad_start_model);
            // The same cached-language cell is shared by AppState (commands/tray/popup) and the
            // backend adapter (user-facing backend errors).
            let lang_handle = adapter.lang_handle();
            let backend: Arc<dyn CoreBackend> = Arc::new(adapter);
            let wav = find_resource(&handle, ALERT_WAV);
            if wav.is_none() {
                log_line("warn: alert.wav not found in resources");
            }
            // Do not probe DirectShow on the UI thread during setup. The engine's
            // camera-status-changed events (and the UI's get_camera_status command) keep this fresh;
            // the tray only reads it for the CameraLost tooltip.
            let initial_camera = if has_test_camera {
                CameraStatus::Connected {
                    name: i18n::camera_selftest_name(Lang::from_u8(lang_handle.load(Ordering::Relaxed))).into(),
                }
            } else {
                CameraStatus::NoCamera
            };
            app.manage(AppState {
                backend: backend.clone(),
                lang: lang_handle,
                popup,
                wav,
                tray: Mutex::new(None),
                alert_count: AtomicU64::new(0),
                camera_status: Mutex::new(initial_camera),
                engine_error: Mutex::new(None),
            });

            build_tray(&handle).map_err(|e| {
                log_line(&format!("tray_failed {e}"));
                e
            })?;

            // Reconcile the autostart registry with the persisted setting (default off ->
            // removes only our own stale value; never touches other Run entries).
            let settings = backend.get_settings();
            if let Err(e) = autostart::apply(settings.autostart) {
                log_line(&format!("autostart_reconcile_error {e}"));
            }
            log_line(&format!(
                "autostart setting={} registry_present={}",
                settings.autostart,
                autostart::is_enabled()
            ));

            if autostart_launch {
                log_line("autostart_launch silent");
                match backend.auto_resume() {
                    Ok(Some(st)) => log_line(&format!("autostart_resume {}", engine_label(&st))),
                    Ok(None) => log_line("autostart_resume none"),
                    Err(e) => log_line(&format!("autostart_resume_error {e}")),
                }
            }

            if no_window || autostart_launch || selftest {
                log_line("startup_without_window");
            } else if let Err(e) = ensure_main_window(&handle) {
                // Never crash the whole app (and lose the tray) because the webview could
                // not be created; keep running and let the tray retry "打开主界面" later.
                log_line(&format!("main_window_failed {e}"));
            }

            if selftest {
                spawn_selftest(handle.clone(), quit_after, has_test_camera);
            }
            Ok(())
        });

    let app = builder
        .build(tauri::generate_context!())
        .expect("error while building Boss Detector");
    log_line("app_built");

    app.run(|_app_handle, event| match &event {
        RunEvent::ExitRequested { code, api, .. } => {
            if code.is_none() {
                // Last window destroyed: keep the tray + detection alive.
                api.prevent_exit();
                log_line("exit_requested_prevented");
            } else {
                log_line(&format!("exit_requested_code {code:?}"));
            }
        }
        RunEvent::Exit => log_line("app_exit"),
        RunEvent::WindowEvent { label, event, .. } => {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                log_line(&format!("window_destroyed label={label}"));
            }
        }
        _ => {}
    });
    log_line("app_run_returned");
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev_resource_fallback_is_debug_or_explicit_only() {
        assert!(dev_resources_fallback_allowed(true, false));
        assert!(dev_resources_fallback_allowed(false, true));
        assert!(!dev_resources_fallback_allowed(false, false), "release must not use workspace resources");
    }

    #[test]
    fn log_rotation_keeps_bounded_files() {
        let dir = std::env::temp_dir().join(format!("boss-detector-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app.log");
        let max = 400u64;
        let line = format!("[12:00:00] {}\n", "x".repeat(80));
        for _ in 0..20 {
            append_log(&path, &line, max);
        }
        let active = std::fs::metadata(&path).unwrap().len();
        let backup = std::fs::metadata(format!("{}.1", path.display())).unwrap().len();
        assert!(active <= max, "active log must stay within the limit: {active}");
        assert!(backup <= max, "backup log must stay within the limit: {backup}");
        assert!(active > 0 && backup > 0, "both files should hold data after rotation");
        assert!(active + backup <= max * 2, "at most two files");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tray_tooltip_distinguishes_camera_failures_and_engine_errors() {
        let profile = adapter::ProfileRef { id: "p1".into(), name: "张伟".into() };
        let lost = EngineStatus::CameraLost { profile: profile.clone(), retrying: true };
        assert_eq!(
            i18n::tray_tooltip(Lang::Zh, &lost, &CameraStatus::NoCamera, false),
            "Boss Detector — 相机已断开，重连中"
        );
        assert!(i18n::tray_tooltip(Lang::Zh, &lost, &CameraStatus::Busy, false).contains("占用"));
        assert!(i18n::tray_tooltip(Lang::Zh, &lost, &CameraStatus::AccessDenied, false).contains("隐私设置"));
        assert!(i18n::tray_tooltip(Lang::Zh, &lost, &CameraStatus::Error { message: "x".into() }, false).contains("相机异常"));
        let monitoring = EngineStatus::Monitoring { profile: profile.clone(), mode: adapter::EngineMode::Active };
        assert!(i18n::tray_tooltip(Lang::Zh, &monitoring, &CameraStatus::NoCamera, false).contains("检测中：张伟"));
        let paused = EngineStatus::Paused { reason: "user".into(), profile: Some(profile) };
        assert!(i18n::tray_tooltip(Lang::Zh, &paused, &CameraStatus::NoCamera, false).contains("已暂停"));
        assert_eq!(
            i18n::tray_tooltip(Lang::Zh, &EngineStatus::Stopped, &CameraStatus::NoCamera, false),
            "Boss Detector — 待机中"
        );
        assert!(i18n::tray_tooltip(Lang::Zh, &EngineStatus::Stopped, &CameraStatus::NoCamera, true)
            .contains("识别组件加载失败"));

        // English tooltips (no Chinese text except user data such as the profile name).
        let en_no_cjk = |s: &str| !s.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c));
        let en_idle = i18n::tray_tooltip(Lang::En, &EngineStatus::Stopped, &CameraStatus::NoCamera, false);
        assert_eq!(en_idle, "Boss Detector — Idle");
        assert!(en_no_cjk(&en_idle));
        let en_err = i18n::tray_tooltip(Lang::En, &EngineStatus::Stopped, &CameraStatus::NoCamera, true);
        assert!(en_err.contains("Detection stopped"), "{en_err}");
        assert!(en_no_cjk(&en_err));
        let en_lost = i18n::tray_tooltip(Lang::En, &lost, &CameraStatus::NoCamera, false);
        assert!(en_lost.contains("Camera disconnected"), "{en_lost}");
        assert!(en_no_cjk(&en_lost));
        let en_mon = i18n::tray_tooltip(Lang::En, &monitoring, &CameraStatus::NoCamera, false);
        assert!(en_mon.contains("Monitoring: 张伟"), "{en_mon}");
        // Tray menu label refresh is a pure function (i18n::tray_menu_texts): the same status gives
        // the localized pause/resume/stop/quit labels and enabled flags for the current engine state.
        let zh_paused = i18n::tray_menu_texts(Lang::Zh, &paused);
        assert_eq!(zh_paused.pause_resume, "恢复检测");
        assert!(zh_paused.pause_resume_enabled && zh_paused.stop_enabled);
        let en_paused = i18n::tray_menu_texts(Lang::En, &paused);
        assert_eq!(en_paused.pause_resume, "Resume Detection");
        assert_eq!(en_paused.show, "Open Main Window");
        assert_eq!(en_paused.stop, "Stop Detection");
        assert_eq!(en_paused.quit, "Quit");
        let en_stopped = i18n::tray_menu_texts(Lang::En, &EngineStatus::Stopped);
        assert!(!en_stopped.pause_resume_enabled && !en_stopped.stop_enabled);
    }

    #[test]
    fn language_preference_resolves_and_maps_to_the_core() {
        // System follows the OS language; explicit zh/en override it.
        assert_eq!(i18n::resolve(boss_core::LanguagePref::System, Lang::Zh), Lang::Zh);
        assert_eq!(i18n::resolve(boss_core::LanguagePref::System, Lang::En), Lang::En);
        assert_eq!(i18n::resolve(boss_core::LanguagePref::Zh, Lang::En), Lang::Zh);
        assert_eq!(i18n::resolve(boss_core::LanguagePref::En, Lang::Zh), Lang::En);
        let sys = i18n::system_language();
        assert!(sys == Lang::Zh || sys == Lang::En);
        assert!(sys.code() == "zh" || sys.code() == "en");
        for l in [Lang::Zh, Lang::En] {
            assert_eq!(Lang::from_u8(l.as_u8()), l);
        }
        // The shell settings JSON language maps 1:1 to the core preference (default System).
        assert_eq!(adapter::Language::System.to_core(), boss_core::LanguagePref::System);
        assert_eq!(adapter::Language::Zh.to_core(), boss_core::LanguagePref::Zh);
        assert_eq!(adapter::Language::En.to_core(), boss_core::LanguagePref::En);
        assert_eq!(Settings::default().language, adapter::Language::System);
        // Unknown language values are rejected by the shell's strict Settings deserialization.
        assert!(serde_json::from_str::<Settings>(r#"{"language":"fr"}"#).is_err());
        for (text, lang) in [("system", adapter::Language::System), ("zh", adapter::Language::Zh), ("en", adapter::Language::En)] {
            let s: Settings = serde_json::from_str(&format!("{{\"language\":\"{text}\"}}")).unwrap();
            assert_eq!(s.language, lang);
        }
    }
    #[test]
    fn log_messages_are_sanitized_before_writing() {
        let line = adapter::sanitize_log_text("engine_failure msg=a\n[00:00:00] forged\r\tline");
        assert!(!line.contains('\n') && !line.contains('\r') && !line.contains('\t'));
        assert!(line.chars().count() <= adapter::LOG_MESSAGE_MAX_CHARS + 1);
    }
}
