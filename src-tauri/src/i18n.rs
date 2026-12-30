//! Shell localization: effective `Lang`, OS language detection, preference resolution and
//! the user-visible message catalogs for the tray, popup, native dialogs, settings validation,
//! core error mapping and camera/engine status messages.
//!
//! Log lines are diagnostics and stay English (never localized). English strings for the UI are
//! checked to contain no Chinese characters in the unit tests.

use crate::adapter::{CameraStatus, EngineStatus};
use boss_core::profile::QualityWarning;
use boss_core::{CameraError, CoreError, LanguagePref};
use windows::Win32::Globalization::GetUserDefaultUILanguage;

/// Effective UI language of the shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Zh,
    En,
}

impl Lang {
    /// Stable byte for the shared cache (`AtomicU8` in `AppState` and the core backend).
    pub const fn as_u8(self) -> u8 {
        match self {
            Lang::Zh => 0,
            Lang::En => 1,
        }
    }

    /// Inverse of [`Lang::as_u8`]; unknown bytes fall back to Chinese (the pre-i18n language).
    pub const fn from_u8(v: u8) -> Lang {
        match v {
            1 => Lang::En,
            _ => Lang::Zh,
        }
    }

    /// Language code exposed to the UI (`get_system_language`): "zh" or "en".
    pub const fn code(self) -> &'static str {
        match self {
            Lang::Zh => "zh",
            Lang::En => "en",
        }
    }

    /// Exhaustive zh/en selection.
    fn t(self, zh: &'static str, en: &'static str) -> &'static str {
        match self {
            Lang::Zh => zh,
            Lang::En => en,
        }
    }
}

/// Resolve the persisted preference against the OS/UI language: `System` follows `system`.
pub fn resolve(pref: LanguagePref, system: Lang) -> Lang {
    match pref {
        LanguagePref::System => system,
        LanguagePref::Zh => Lang::Zh,
        LanguagePref::En => Lang::En,
    }
}

/// OS UI language via `GetUserDefaultUILanguage()`: LANGID primary language 0x04 (Chinese) -> `Zh`,
/// every other primary language -> `En`.
pub fn system_language() -> Lang {
    let langid = unsafe { GetUserDefaultUILanguage() };
    if (langid & 0x03FF) == 0x04 {
        Lang::Zh
    } else {
        Lang::En
    }
}

// ---------------------------------------------------------------------------
// Tray
// ---------------------------------------------------------------------------

/// Menu texts and enabled flags for the tray menu, derived from the current engine status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrayMenuTexts {
    pub show: &'static str,
    pub pause_resume: &'static str,
    pub stop: &'static str,
    pub quit: &'static str,
    pub pause_resume_enabled: bool,
    pub stop_enabled: bool,
}

pub fn tray_show(lang: Lang) -> &'static str {
    lang.t("打开主界面", "Open Main Window")
}

pub fn tray_pause(lang: Lang) -> &'static str {
    lang.t("暂停检测", "Pause Detection")
}

pub fn tray_resume(lang: Lang) -> &'static str {
    lang.t("恢复检测", "Resume Detection")
}

pub fn tray_stop(lang: Lang) -> &'static str {
    lang.t("停止检测", "Stop Detection")
}

pub fn tray_quit(lang: Lang) -> &'static str {
    lang.t("退出", "Quit")
}

/// Pure tray menu text/enabled-state mapping (unit-tested; used by `update_tray`).
pub fn tray_menu_texts(lang: Lang, status: &EngineStatus) -> TrayMenuTexts {
    let (pause_resume, pause_resume_enabled, stop_enabled) = match status {
        EngineStatus::Stopped => (tray_pause(lang), false, false),
        EngineStatus::Monitoring { .. } => (tray_pause(lang), true, true),
        EngineStatus::Paused { .. } => (tray_resume(lang), true, true),
        EngineStatus::CameraLost { .. } => (tray_pause(lang), false, true),
    };
    TrayMenuTexts {
        show: tray_show(lang),
        pause_resume,
        stop: tray_stop(lang),
        quit: tray_quit(lang),
        pause_resume_enabled,
        stop_enabled,
    }
}

/// Tray tooltip. While the engine is reconnecting, the last camera status explains why
/// (Busy / AccessDenied / Error); a stopped session with a recorded engine error keeps an
/// explicit error tooltip.
pub fn tray_tooltip(lang: Lang, status: &EngineStatus, camera: &CameraStatus, engine_error: bool) -> String {
    match status {
        EngineStatus::Stopped => {
            if engine_error {
                lang.t(
                    "Boss Detector — 检测已停止：识别组件加载失败",
                    "Boss Detector — Detection stopped: failed to load the recognition components",
                )
                .to_string()
            } else {
                lang.t("Boss Detector — 待机中", "Boss Detector — Idle").to_string()
            }
        }
        EngineStatus::Monitoring { profile, .. } => match lang {
            Lang::Zh => format!("Boss Detector — 检测中：{}", profile.name),
            Lang::En => format!("Boss Detector — Monitoring: {}", profile.name),
        },
        EngineStatus::Paused { .. } => lang.t("Boss Detector — 已暂停", "Boss Detector — Paused").to_string(),
        EngineStatus::CameraLost { .. } => {
            let (zh, en) = match camera {
                CameraStatus::Busy => ("Boss Detector — 相机被占用，重试中", "Boss Detector — Camera is in use, retrying"),
                CameraStatus::AccessDenied => (
                    "Boss Detector — 无法访问相机，请检查隐私设置",
                    "Boss Detector — Cannot access the camera, check privacy settings",
                ),
                CameraStatus::Error { .. } => ("Boss Detector — 相机异常，重试中", "Boss Detector — Camera error, retrying"),
                _ => ("Boss Detector — 相机已断开，重连中", "Boss Detector — Camera disconnected, reconnecting"),
            };
            lang.t(zh, en).to_string()
        }
    }
}

// ---------------------------------------------------------------------------
// Alert popup
// ---------------------------------------------------------------------------

pub fn popup_window_title(lang: Lang) -> &'static str {
    lang.t("Boss Detector 提醒", "Boss Detector Alert")
}

pub fn popup_header(lang: Lang) -> &'static str {
    lang.t("发现目标", "Target detected")
}

pub fn popup_title(lang: Lang, name: &str) -> String {
    match lang {
        Lang::Zh => format!("发现目标：{name}"),
        Lang::En => format!("Target detected: {name}"),
    }
}

pub fn popup_open_main(lang: Lang) -> &'static str {
    lang.t("打开主界面", "Open Main Window")
}

pub fn popup_dismiss(lang: Lang) -> &'static str {
    lang.t("知道了", "Got it")
}

pub fn popup_sound_played(lang: Lang) -> &'static str {
    lang.t("提示音已播放", "Sound played")
}

pub fn popup_sound_failed(lang: Lang) -> &'static str {
    lang.t("提示音播放失败", "Sound failed")
}

pub fn popup_sound_missing(lang: Lang) -> &'static str {
    lang.t("未找到提示音", "No sound file")
}

/// Popup body line: time · [sound note ·] countdown.
pub fn popup_body(lang: Lang, time: &str, sound_note: &str, remaining_secs: u32) -> String {
    match lang {
        Lang::Zh => {
            if sound_note.is_empty() {
                format!("{time} · {remaining_secs} 秒后自动关闭")
            } else {
                format!("{time} · {sound_note} · {remaining_secs} 秒后自动关闭")
            }
        }
        Lang::En => {
            if sound_note.is_empty() {
                format!("{time} · closes in {remaining_secs} s")
            } else {
                format!("{time} · {sound_note} · closes in {remaining_secs} s")
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Native dialogs
// ---------------------------------------------------------------------------

pub fn photo_picker_title(lang: Lang) -> &'static str {
    lang.t(
        "选择目标人物照片（可多选，最多 10 张）",
        "Select photos of the target person (multi-select, up to 10)",
    )
}

/// `GetOpenFileNameW` filter string: label/pattern pairs, double-NUL terminated.
pub fn photo_picker_filter(lang: Lang) -> &'static str {
    lang.t(
        "图片文件\0*.jpg;*.jpeg;*.png;*.bmp;*.webp\0所有文件\0*.*\0\0",
        "Image files\0*.jpg;*.jpeg;*.png;*.bmp;*.webp\0All files\0*.*\0\0",
    )
}

pub fn err_picker_thread(lang: Lang, detail: &str) -> String {
    match lang {
        Lang::Zh => format!("无法启动文件选择线程：{detail}"),
        Lang::En => format!("Failed to start the file picker thread: {detail}"),
    }
}

pub fn err_picker_crashed(lang: Lang) -> &'static str {
    lang.t("文件选择对话框异常退出", "The file picker exited unexpectedly")
}

pub fn err_picker_failed(lang: Lang, code: u32) -> String {
    match lang {
        Lang::Zh => format!("打开文件选择对话框失败（错误码 0x{code:X}）"),
        Lang::En => format!("Failed to open the file picker (error code 0x{code:X})"),
    }
}

pub fn err_open_privacy(lang: Lang, detail: &str) -> String {
    match lang {
        Lang::Zh => format!("无法打开 Windows 相机隐私设置：{detail}"),
        Lang::En => format!("Failed to open Windows camera privacy settings: {detail}"),
    }
}

pub fn err_autostart_update(lang: Lang, detail: &str) -> String {
    match lang {
        Lang::Zh => format!("无法更新开机自启设置：{detail}"),
        Lang::En => format!("Failed to update the start-with-Windows setting: {detail}"),
    }
}

// ---------------------------------------------------------------------------
// Photo quality warnings
// ---------------------------------------------------------------------------

pub fn quality_warning(lang: Lang, warning: &QualityWarning) -> &'static str {
    match warning {
        QualityWarning::FaceTooSmall => lang.t(
            "人脸占画面比例过小，建议靠近镜头重新拍摄",
            "The face is too small in the frame; move closer to the camera and retake the photo",
        ),
        QualityWarning::Blurry => lang.t(
            "照片偏模糊，可能影响识别效果",
            "The photo is blurry and may reduce recognition accuracy",
        ),
        QualityWarning::LowDetScore => lang.t(
            "人脸置信度偏低，建议更换更清晰的正面照片",
            "Low face confidence; use a clearer frontal photo",
        ),
    }
}

// ---------------------------------------------------------------------------
// Settings validation
// ---------------------------------------------------------------------------

/// Localized display name of a timing setting key (same keys as `TIMING_RANGES`).
pub fn timing_name(lang: Lang, key: &str) -> &'static str {
    match (lang, key) {
        (Lang::Zh, "leave_cooldown_secs") => "离开后重新布防",
        (Lang::Zh, "confirm_window_ms") => "确认窗口",
        (Lang::Zh, "scan_duration_secs") => "启动扫描时长",
        (Lang::Zh, "active_exit_after_secs") => "活跃转待机",
        (Lang::Zh, "deep_idle_after_secs") => "进入深度休眠",
        (Lang::Zh, "heartbeat_secs") => "待机心跳检测间隔",
        (Lang::Zh, "popup_auto_close_secs") => "提醒弹窗自动关闭",
        (Lang::Zh, _) => "设置项",
        (Lang::En, "leave_cooldown_secs") => "Re-arm cooldown",
        (Lang::En, "confirm_window_ms") => "Confirmation window",
        (Lang::En, "scan_duration_secs") => "Startup scan duration",
        (Lang::En, "active_exit_after_secs") => "Active-to-idle delay",
        (Lang::En, "deep_idle_after_secs") => "Deep idle delay",
        (Lang::En, "heartbeat_secs") => "Idle heartbeat interval",
        (Lang::En, "popup_auto_close_secs") => "Alert popup auto-close delay",
        (Lang::En, _) => "Setting",
    }
}

pub fn settings_range_error(lang: Lang, key: &str, min: u32, max: u32, value: u32) -> String {
    let name = timing_name(lang, key);
    match lang {
        Lang::Zh => format!("{name}需在 {min}–{max} 之间（当前 {value}）"),
        Lang::En => format!("{name} must be between {min} and {max} (current {value})"),
    }
}

pub fn settings_gap_error(lang: Lang, gap: u32, deep: u32, active: u32, min_deep: u32) -> String {
    match lang {
        Lang::Zh => format!(
            "进入深度休眠时间必须不少于「活跃转待机」+{gap} 秒（当前 {deep} 秒与 {active} 秒，至少需 {min_deep} 秒）"
        ),
        Lang::En => format!(
            "Deep idle delay must be at least the Active-to-idle delay + {gap} s (currently {deep} s and {active} s; at least {min_deep} s required)"
        ),
    }
}

// ---------------------------------------------------------------------------
// Core error mapping (shell -> UI messages)
// ---------------------------------------------------------------------------

pub fn core_error(lang: Lang, e: &CoreError) -> String {
    match e {
        CoreError::NameEmpty => lang.t("请输入姓名（1–30 个字符）", "Enter a name (1–30 characters)").into(),
        CoreError::NameTooLong { .. } => {
            lang.t("姓名不能超过 30 个字符", "The name must be 30 characters or fewer").into()
        }
        CoreError::DuplicateName { .. } => lang
            .t(
                "已存在同名档案，请换一个名字",
                "A profile with this name already exists; choose another name",
            )
            .into(),
        CoreError::ProfileNotFound { .. } => {
            lang.t("档案不存在或已被删除", "The profile does not exist or has been deleted").into()
        }
        CoreError::TooManyPhotos { max } => match lang {
            Lang::Zh => format!("最多只能使用 {max} 张照片"),
            Lang::En => format!("You can use at most {max} photos"),
        },
        CoreError::CorruptProfile { .. } => lang
            .t(
                "档案已损坏，请在主页重置该档案后重新学习",
                "The profile is corrupted; reset it from the home screen and enroll again",
            )
            .into(),
        CoreError::Model { path, detail } => match lang {
            Lang::Zh => format!("模型文件加载失败（{path}）：{detail}"),
            Lang::En => format!("Failed to load the model file ({path}): {detail}"),
        },
        CoreError::Runtime { detail } => match lang {
            Lang::Zh => format!("人脸识别运行时加载失败：{detail}"),
            Lang::En => format!("Failed to load the face recognition runtime: {detail}"),
        },
        CoreError::Encryption { detail } => match lang {
            Lang::Zh => format!("无法加密保存档案：{detail}"),
            Lang::En => format!("Failed to encrypt and save the profile: {detail}"),
        },
        CoreError::Io { context, detail } => match lang {
            Lang::Zh => format!("文件读写失败（{context}）：{detail}"),
            Lang::En => format!("File read/write failed ({context}): {detail}"),
        },
        CoreError::Settings { detail } => match lang {
            Lang::Zh => format!("设置读写失败：{detail}"),
            Lang::En => format!("Failed to read or write settings: {detail}"),
        },
        CoreError::Engine { detail } => match lang {
            Lang::Zh => format!("检测引擎错误：{detail}"),
            Lang::En => format!("Detection engine error: {detail}"),
        },
        CoreError::InvalidProfileId { .. } => lang.t("档案标识无效", "Invalid profile id").into(),
        CoreError::Camera(c) => match lang {
            Lang::Zh => format!("相机错误：{}", c.detail()),
            Lang::En => format!("Camera error: {}", c.detail()),
        },
        CoreError::InvalidPhoto { detail } => match lang {
            Lang::Zh => format!("无法解码照片：{detail}"),
            Lang::En => format!("Failed to decode the photo: {detail}"),
        },
        CoreError::PhotoTooLarge { .. } => {
            lang.t("单张照片不能超过 20 MB", "A photo must not exceed 20 MB").into()
        }
        CoreError::NoFace => {
            lang.t("未检测到人脸，请更换清晰的正面照片", "No face detected; use a clear frontal photo").into()
        }
        CoreError::MultipleFaces { count } => match lang {
            Lang::Zh => format!("检测到 {count} 张人脸，请提供仅包含目标人物的单人照"),
            Lang::En => format!("{count} faces detected; provide a single-person photo of the target only"),
        },
    }
}

// ---------------------------------------------------------------------------
// Detection start / engine / camera messages (core_backend)
// ---------------------------------------------------------------------------

pub fn model_files_missing_for_start(lang: Lang) -> &'static str {
    lang.t(
        "识别模型文件缺失，无法开始检测。请重新安装应用。",
        "The face recognition model file is missing, so detection cannot start. Reinstall the application.",
    )
}

pub fn runtime_missing_for_start(lang: Lang) -> &'static str {
    lang.t(
        "识别组件缺失（onnxruntime.dll），无法开始检测。请重新安装应用。",
        "The face recognition runtime (onnxruntime.dll) is missing, so detection cannot start. Reinstall the application.",
    )
}

pub fn runtime_load_failed_for_start(lang: Lang) -> &'static str {
    lang.t(
        "识别组件加载失败（ONNX Runtime 无法加载），无法开始检测。请重新安装应用；若仍失败，请重启电脑后重试。",
        "Failed to load the face recognition runtime (ONNX Runtime could not be loaded), so detection cannot start. Reinstall the application; if it still fails, restart the computer and try again.",
    )
}

pub fn model_load_failed_for_start(lang: Lang) -> &'static str {
    lang.t(
        "识别模型加载失败，无法开始检测。请重新安装应用；若仍失败，请重启电脑后重试。",
        "Failed to load the face recognition model, so detection cannot start. Reinstall the application; if it still fails, restart the computer and try again.",
    )
}

pub fn profile_missing_features(lang: Lang) -> &'static str {
    lang.t(
        "该档案没有可用的人脸特征，请重新学习",
        "This profile has no usable face features; enroll the person again",
    )
}

pub fn engine_start_failed(lang: Lang, detail: &str) -> String {
    match lang {
        Lang::Zh => format!("检测引擎启动失败：{detail}"),
        Lang::En => format!("Failed to start the detection engine: {detail}"),
    }
}

/// Readable message for a camera that could not be opened at detection start.
pub fn camera_start_error(lang: Lang, e: &CameraError) -> String {
    let (zh, en) = match e {
        CameraError::NoCamera | CameraError::NotFound { .. } => (
            "未检测到相机，无法开始检测。请检查相机连接后重试。",
            "No camera detected, so detection cannot start. Check the camera connection and try again.",
        ),
        CameraError::AccessDenied { .. } => (
            "无法访问相机：请在 Windows 设置 → 隐私和安全性 → 相机 中允许桌面应用访问相机，然后重试。",
            "Cannot access the camera: in Windows Settings → Privacy & security → Camera, allow desktop apps to access the camera, then try again.",
        ),
        CameraError::Busy { .. } => (
            "相机正被其他程序占用，无法开始检测。请关闭占用相机的程序后重试。",
            "The camera is in use by another application, so detection cannot start. Close the application using the camera and try again.",
        ),
        CameraError::UnsupportedFormat { .. } => (
            "相机不支持所需的视频格式（1280×720），请更换相机或更新驱动后重试。",
            "The camera does not support the required video format (1280×720). Use another camera or update its driver and try again.",
        ),
        CameraError::DeviceLost { .. } => (
            "相机连接已断开，请重新连接相机后重试。",
            "The camera was disconnected. Reconnect the camera and try again.",
        ),
        CameraError::Timeout { .. } => (
            "相机没有响应，请重新连接相机后重试。",
            "The camera is not responding. Reconnect the camera and try again.",
        ),
        CameraError::Other { .. } => (
            "无法打开相机，请检查相机连接与占用情况后重试。",
            "Cannot open the camera. Check the camera connection and whether it is in use, then try again.",
        ),
    };
    lang.t(zh, en).to_string()
}

/// Readable message for a fatal runtime engine error; the raw detail only goes to the
/// sanitized log. Kept generic so paths / internal identifiers are not shown in the UI.
pub fn engine_failure_message(lang: Lang, detail: &str) -> String {
    let d = detail.to_ascii_lowercase();
    let looks_like_load = ["model", "onnx", "load", "runtime", "analyzer", "init_ort", "session"]
        .iter()
        .any(|k| d.contains(k));
    let (zh, en) = if looks_like_load {
        (
            "识别组件加载失败，检测已停止。请重新启动应用后重试；若仍失败，请重新安装应用。",
            "Failed to load the recognition components; detection has stopped. Restart the application and try again; if it still fails, reinstall the application.",
        )
    } else {
        (
            "检测引擎发生错误，检测已停止。请重新启动应用后重试。",
            "The detection engine encountered an error; detection has stopped. Restart the application and try again.",
        )
    };
    lang.t(zh, en).to_string()
}

pub fn camera_selftest_name(lang: Lang) -> &'static str {
    lang.t("自测模拟相机", "Self-test camera")
}

// ---------------------------------------------------------------------------
// Learning / profile / detection commands (core_backend)
// ---------------------------------------------------------------------------

pub fn model_files_missing_for_learning(lang: Lang) -> &'static str {
    lang.t(
        "模型文件缺失，无法分析照片（请检查安装资源）",
        "Model files are missing; cannot analyze photos (check the installed resources)",
    )
}

pub fn face_model_load_failed(lang: Lang, detail: &str) -> String {
    match lang {
        Lang::Zh => format!("无法加载人脸模型：{detail}"),
        Lang::En => format!("Failed to load the face model: {detail}"),
    }
}

pub fn photo_read_failed(lang: Lang) -> &'static str {
    lang.t(
        "无法读取该文件，请确认文件存在且可访问",
        "Cannot read this file; make sure it exists and is accessible",
    )
}

pub fn photo_too_large(lang: Lang) -> &'static str {
    lang.t("单张照片不能超过 20 MB", "A photo must not exceed 20 MB")
}

pub fn learning_engine_unavailable(lang: Lang) -> &'static str {
    lang.t("学习引擎不可用，请重试", "The enrollment engine is unavailable; try again")
}

pub fn photo_no_face(lang: Lang) -> &'static str {
    lang.t("未检测到人脸，请更换清晰的正面照片", "No face detected; use a clear frontal photo")
}

pub fn photo_multiple_faces(lang: Lang, count: usize) -> String {
    match lang {
        Lang::Zh => format!("检测到 {count} 张人脸，请提供仅包含目标人物的单人照"),
        Lang::En => format!("{count} faces detected; provide a single-person photo of the target only"),
    }
}

pub fn photo_invalid_format(lang: Lang) -> &'static str {
    lang.t(
        "无法解码该图片，仅支持 JPG / JPEG / PNG / BMP / WebP",
        "Cannot decode this image; only JPG / JPEG / PNG / BMP / WebP are supported",
    )
}

pub fn photo_analysis_failed(lang: Lang, detail: &str) -> String {
    match lang {
        Lang::Zh => format!("照片分析失败：{detail}"),
        Lang::En => format!("Photo analysis failed: {detail}"),
    }
}

pub fn save_no_photos(lang: Lang) -> &'static str {
    lang.t("请至少添加一张可用的人脸照片", "Add at least one usable face photo")
}

pub fn save_too_many_photos(lang: Lang, max: usize) -> String {
    match lang {
        Lang::Zh => format!("最多只能使用 {max} 张照片"),
        Lang::En => format!("You can use at most {max} photos"),
    }
}

pub fn photo_analysis_expired(lang: Lang) -> &'static str {
    lang.t("照片分析结果已失效，请重新选择照片", "The photo analysis results have expired; select the photos again")
}

pub fn profile_delete_file_failed(lang: Lang, detail: &str) -> String {
    match lang {
        Lang::Zh => format!("无法删除档案文件：{detail}"),
        Lang::En => format!("Failed to delete the profile file: {detail}"),
    }
}

pub fn corrupt_profile_bad_name(lang: Lang) -> &'static str {
    lang.t("档案文件名不合法，无法重置", "Invalid profile file name; cannot reset")
}

pub fn no_running_detection(lang: Lang) -> &'static str {
    lang.t("当前没有正在进行的检测", "No detection is currently running")
}

pub fn no_paused_detection(lang: Lang) -> &'static str {
    lang.t("当前没有已暂停的检测", "No detection is currently paused")
}

pub fn no_resume_target(lang: Lang) -> &'static str {
    lang.t("没有可恢复的检测目标", "There is no detection target to resume")
}

pub fn engine_not_running(lang: Lang) -> &'static str {
    lang.t("检测引擎未在运行，请重新开始检测", "The detection engine is not running; start detection again")
}

pub fn selftest_camera_disabled(lang: Lang) -> &'static str {
    lang.t("未启用自测模拟相机", "Self-test camera is not enabled")
}

pub fn selftest_other_sample_missing(lang: Lang) -> &'static str {
    lang.t(
        "未配置对照样本（BOSS_DETECTOR_TEST_CAMERA_OTHER_IMAGE）",
        "No comparison sample configured (BOSS_DETECTOR_TEST_CAMERA_OTHER_IMAGE)",
    )
}

pub fn selftest_unknown_sample(lang: Lang, variant: &str) -> String {
    match lang {
        Lang::Zh => format!("未知的相机样本：{variant}"),
        Lang::En => format!("Unknown camera sample: {variant}"),
    }
}

pub fn background_task_failed(lang: Lang, detail: &str) -> String {
    match lang {
        Lang::Zh => format!("后台任务失败：{detail}"),
        Lang::En => format!("Background task failed: {detail}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapter::{EngineMode, ProfileRef};

    fn has_cjk(s: &str) -> bool {
        s.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
    }

    #[test]
    fn resolve_maps_preference_against_the_system_language() {
        assert_eq!(resolve(LanguagePref::System, Lang::Zh), Lang::Zh);
        assert_eq!(resolve(LanguagePref::System, Lang::En), Lang::En);
        assert_eq!(resolve(LanguagePref::Zh, Lang::En), Lang::Zh);
        assert_eq!(resolve(LanguagePref::En, Lang::Zh), Lang::En);
    }

    #[test]
    fn lang_bytes_roundtrip_and_codes_are_valid() {
        for lang in [Lang::Zh, Lang::En] {
            assert_eq!(Lang::from_u8(lang.as_u8()), lang);
        }
        assert_eq!(Lang::Zh.code(), "zh");
        assert_eq!(Lang::En.code(), "en");
        let sys = system_language();
        assert!(sys.code() == "zh" || sys.code() == "en", "system language code: {}", sys.code());
    }

    #[test]
    fn tray_menu_texts_cover_statuses_in_both_languages() {
        let profile = ProfileRef { id: "p1".into(), name: "张伟".into() };
        let monitoring = EngineStatus::Monitoring { profile: profile.clone(), mode: EngineMode::Active };
        let paused = EngineStatus::Paused { reason: "user".into(), profile: Some(profile.clone()) };
        let lost = EngineStatus::CameraLost { profile, retrying: true };

        let zh = tray_menu_texts(Lang::Zh, &EngineStatus::Stopped);
        assert_eq!((zh.show, zh.pause_resume, zh.stop, zh.quit), ("打开主界面", "暂停检测", "停止检测", "退出"));
        assert!(!zh.pause_resume_enabled && !zh.stop_enabled);
        let en = tray_menu_texts(Lang::En, &EngineStatus::Stopped);
        assert_eq!(en.show, "Open Main Window");
        assert_eq!(en.pause_resume, "Pause Detection");
        assert_eq!(en.stop, "Stop Detection");
        assert_eq!(en.quit, "Quit");
        assert!(!en.pause_resume_enabled && !en.stop_enabled);
        for text in [en.show, en.pause_resume, en.stop, en.quit] {
            assert!(!has_cjk(text), "English tray menu text must not contain Chinese: {text}");
        }

        let en_mon = tray_menu_texts(Lang::En, &monitoring);
        assert_eq!(en_mon.pause_resume, "Pause Detection");
        assert!(en_mon.pause_resume_enabled && en_mon.stop_enabled);
        let en_paused = tray_menu_texts(Lang::En, &paused);
        assert_eq!(en_paused.pause_resume, "Resume Detection");
        assert!(en_paused.pause_resume_enabled && en_paused.stop_enabled);
        let en_lost = tray_menu_texts(Lang::En, &lost);
        assert_eq!(en_lost.pause_resume, "Pause Detection");
        assert!(!en_lost.pause_resume_enabled && en_lost.stop_enabled);
        let zh_paused = tray_menu_texts(Lang::Zh, &paused);
        assert_eq!(zh_paused.pause_resume, "恢复检测");
        let zh_lost = tray_menu_texts(Lang::Zh, &lost);
        assert!(!zh_lost.pause_resume_enabled && zh_lost.stop_enabled);
    }

    #[test]
    fn tray_tooltip_is_localized() {
        let profile = ProfileRef { id: "p1".into(), name: "张伟".into() };
        let monitoring = EngineStatus::Monitoring { profile: profile.clone(), mode: EngineMode::Active };
        let paused = EngineStatus::Paused { reason: "user".into(), profile: Some(profile.clone()) };
        let lost = EngineStatus::CameraLost { profile, retrying: true };
        assert_eq!(tray_tooltip(Lang::Zh, &lost, &CameraStatus::NoCamera, false), "Boss Detector — 相机已断开，重连中");
        assert!(tray_tooltip(Lang::Zh, &lost, &CameraStatus::Busy, false).contains("占用"));
        assert!(tray_tooltip(Lang::Zh, &lost, &CameraStatus::AccessDenied, false).contains("隐私设置"));
        assert!(tray_tooltip(Lang::Zh, &lost, &CameraStatus::Error { message: "x".into() }, false).contains("相机异常"));
        assert!(tray_tooltip(Lang::Zh, &monitoring, &CameraStatus::NoCamera, false).contains("检测中：张伟"));
        assert!(tray_tooltip(Lang::Zh, &paused, &CameraStatus::NoCamera, false).contains("已暂停"));
        assert_eq!(tray_tooltip(Lang::Zh, &EngineStatus::Stopped, &CameraStatus::NoCamera, false), "Boss Detector — 待机中");
        // A stopped session with an engine error keeps the explicit error tooltip.
        assert!(tray_tooltip(Lang::Zh, &EngineStatus::Stopped, &CameraStatus::NoCamera, true).contains("识别组件加载失败"));

        let en_idle = tray_tooltip(Lang::En, &EngineStatus::Stopped, &CameraStatus::NoCamera, false);
        assert_eq!(en_idle, "Boss Detector — Idle");
        let en_mon = tray_tooltip(Lang::En, &monitoring, &CameraStatus::NoCamera, false);
        assert!(en_mon.contains("Monitoring: 张伟"), "{en_mon}");
        assert!(tray_tooltip(Lang::En, &paused, &CameraStatus::NoCamera, false).contains("Paused"));
        let en_lost = tray_tooltip(Lang::En, &lost, &CameraStatus::NoCamera, false);
        assert!(en_lost.contains("Camera disconnected"), "{en_lost}");
        assert!(tray_tooltip(Lang::En, &lost, &CameraStatus::Busy, false).contains("in use"));
        assert!(tray_tooltip(Lang::En, &lost, &CameraStatus::AccessDenied, false).contains("privacy"));
        assert!(tray_tooltip(Lang::En, &lost, &CameraStatus::Error { message: "x".into() }, false).contains("Camera error"));
        let en_err = tray_tooltip(Lang::En, &EngineStatus::Stopped, &CameraStatus::NoCamera, true);
        assert!(en_err.contains("Detection stopped"), "{en_err}");
        for s in [&en_idle, &en_err, &en_lost] {
            assert!(!has_cjk(s), "English tooltip must not contain Chinese: {s}");
        }
        // The monitoring tooltip embeds the user-provided profile name; only the template is English.
        assert!(en_mon.starts_with("Boss Detector — Monitoring: "), "{en_mon}");
    }

    #[test]
    fn popup_texts_are_localized() {
        assert_eq!(popup_title(Lang::Zh, "张伟"), "发现目标：张伟");
        assert_eq!(popup_title(Lang::En, "张伟"), "Target detected: 张伟");
        assert_eq!(popup_body(Lang::Zh, "12:00:00", "", 7), "12:00:00 · 7 秒后自动关闭");
        assert_eq!(
            popup_body(Lang::Zh, "12:00:00", popup_sound_played(Lang::Zh), 7),
            "12:00:00 · 提示音已播放 · 7 秒后自动关闭"
        );
        assert_eq!(popup_body(Lang::En, "12:00:00", "", 7), "12:00:00 · closes in 7 s");
        assert_eq!(
            popup_body(Lang::En, "12:00:00", popup_sound_played(Lang::En), 7),
            "12:00:00 · Sound played · closes in 7 s"
        );
        let texts = [
            popup_window_title(Lang::En),
            popup_header(Lang::En),
            popup_open_main(Lang::En),
            popup_dismiss(Lang::En),
            popup_sound_played(Lang::En),
            popup_sound_failed(Lang::En),
            popup_sound_missing(Lang::En),
        ];
        for t in texts {
            assert!(!has_cjk(t), "English popup text must not contain Chinese: {t}");
        }
        assert_eq!(popup_window_title(Lang::Zh), "Boss Detector 提醒");
        assert_eq!(popup_header(Lang::Zh), "发现目标");
        assert_eq!(popup_open_main(Lang::Zh), "打开主界面");
        assert_eq!(popup_dismiss(Lang::Zh), "知道了");
        assert_eq!(popup_window_title(Lang::En), "Boss Detector Alert");
        assert_eq!(popup_open_main(Lang::En), "Open Main Window");
        assert_eq!(popup_dismiss(Lang::En), "Got it");
        assert_eq!(popup_sound_failed(Lang::Zh), "提示音播放失败");
        assert_eq!(popup_sound_missing(Lang::Zh), "未找到提示音");
        assert_eq!(popup_sound_failed(Lang::En), "Sound failed");
        assert_eq!(popup_sound_missing(Lang::En), "No sound file");
    }

    #[test]
    fn dialog_texts_are_localized_and_filter_is_double_nul_terminated() {
        assert_eq!(photo_picker_title(Lang::Zh), "选择目标人物照片（可多选，最多 10 张）");
        assert!(photo_picker_title(Lang::En).starts_with("Select photos of the target person"));
        assert!(!has_cjk(photo_picker_title(Lang::En)));
        let zh = photo_picker_filter(Lang::Zh);
        assert!(zh.starts_with("图片文件\0*.jpg"), "{zh:?}");
        assert!(zh.ends_with("\0\0"), "filter must be double-NUL terminated");
        let en = photo_picker_filter(Lang::En);
        assert!(en.starts_with("Image files\0*.jpg"), "{en:?}");
        assert!(en.ends_with("\0\0"), "filter must be double-NUL terminated");
        assert!(!has_cjk(&en));
        assert!(!has_cjk(&err_picker_thread(Lang::En, "x")));
        assert!(!has_cjk(err_picker_crashed(Lang::En)));
        assert!(!has_cjk(&err_picker_failed(Lang::En, 0x2)));
        assert!(!has_cjk(&err_open_privacy(Lang::En, "x")));
        assert!(!has_cjk(&err_autostart_update(Lang::En, "x")));
        assert!(err_picker_failed(Lang::Zh, 0x2).contains("0x2"));
        assert!(err_picker_thread(Lang::Zh, "e").contains("无法启动文件选择线程"));
        assert!(err_open_privacy(Lang::Zh, "e").contains("相机隐私设置"));
        assert!(err_autostart_update(Lang::Zh, "e").contains("开机自启"));
    }

    #[test]
    fn settings_validation_messages_are_localized() {
        assert!(settings_range_error(Lang::Zh, "leave_cooldown_secs", 5, 300, 4).contains("离开后重新布防"));
        assert!(settings_range_error(Lang::En, "leave_cooldown_secs", 5, 300, 4)
            .contains("Re-arm cooldown must be between 5 and 300 (current 4)"));
        assert!(settings_range_error(Lang::Zh, "heartbeat_secs", 5, 180, 4).contains("待机心跳检测间隔"));
        assert!(settings_range_error(Lang::En, "popup_auto_close_secs", 3, 60, 2)
            .contains("Alert popup auto-close delay must be between 3 and 60 (current 2)"));
        let zh = settings_gap_error(Lang::Zh, 5, 30, 40, 45);
        assert!(zh.contains("进入深度休眠") && zh.contains("活跃转待机") && zh.contains("至少需 45 秒"), "{zh}");
        let en = settings_gap_error(Lang::En, 5, 30, 40, 45);
        assert!(!has_cjk(&en), "{en}");
        assert!(en.contains("at least 45 s"), "{en}");
        for key in [
            "leave_cooldown_secs",
            "confirm_window_ms",
            "scan_duration_secs",
            "active_exit_after_secs",
            "deep_idle_after_secs",
            "heartbeat_secs",
            "popup_auto_close_secs",
        ] {
            assert!(has_cjk(timing_name(Lang::Zh, key)), "zh name for {key}");
            assert!(!has_cjk(timing_name(Lang::En, key)), "en name for {key}");
        }
    }

    #[test]
    fn english_backend_messages_have_no_chinese() {
        let en = Lang::En;
        let messages = [
            model_files_missing_for_start(en).to_string(),
            runtime_missing_for_start(en).to_string(),
            runtime_load_failed_for_start(en).to_string(),
            model_load_failed_for_start(en).to_string(),
            profile_missing_features(en).to_string(),
            engine_start_failed(en, "x"),
            engine_failure_message(en, "load model failed"),
            engine_failure_message(en, "directshow stopped"),
            model_files_missing_for_learning(en).to_string(),
            face_model_load_failed(en, "x"),
            photo_read_failed(en).to_string(),
            photo_too_large(en).to_string(),
            learning_engine_unavailable(en).to_string(),
            photo_no_face(en).to_string(),
            photo_multiple_faces(en, 3),
            photo_invalid_format(en).to_string(),
            photo_analysis_failed(en, "x"),
            save_no_photos(en).to_string(),
            save_too_many_photos(en, 10),
            photo_analysis_expired(en).to_string(),
            profile_delete_file_failed(en, "x"),
            corrupt_profile_bad_name(en).to_string(),
            no_running_detection(en).to_string(),
            no_paused_detection(en).to_string(),
            no_resume_target(en).to_string(),
            engine_not_running(en).to_string(),
            selftest_camera_disabled(en).to_string(),
            selftest_other_sample_missing(en).to_string(),
            selftest_unknown_sample(en, "other"),
            background_task_failed(en, "x"),
            camera_selftest_name(en).to_string(),
            quality_warning(en, &QualityWarning::FaceTooSmall).to_string(),
            quality_warning(en, &QualityWarning::Blurry).to_string(),
            quality_warning(en, &QualityWarning::LowDetScore).to_string(),
            core_error(en, &CoreError::NoFace),
            core_error(en, &CoreError::NameEmpty),
            core_error(en, &CoreError::NameTooLong { len: 40 }),
            core_error(en, &CoreError::DuplicateName { name: "a".into() }),
            core_error(en, &CoreError::ProfileNotFound { id: "p1".into() }),
            core_error(en, &CoreError::TooManyPhotos { max: 10 }),
            core_error(en, &CoreError::CorruptProfile { id: "p1".into(), detail: "x".into() }),
            core_error(en, &CoreError::Model { path: "m".into(), detail: "d".into() }),
            core_error(en, &CoreError::Runtime { detail: "d".into() }),
            core_error(en, &CoreError::Encryption { detail: "d".into() }),
            core_error(en, &CoreError::Io { context: "c".into(), detail: "d".into() }),
            core_error(en, &CoreError::Settings { detail: "d".into() }),
            core_error(en, &CoreError::Engine { detail: "d".into() }),
            core_error(en, &CoreError::InvalidProfileId { id: "x".into() }),
            core_error(en, &CoreError::InvalidPhoto { detail: "d".into() }),
            core_error(en, &CoreError::PhotoTooLarge { bytes: 1, limit: 2 }),
            core_error(en, &CoreError::MultipleFaces { count: 2 }),
        ];
        for m in &messages {
            assert!(!has_cjk(m), "English message contains Chinese: {m}");
            assert!(!m.is_empty(), "message must not be empty");
        }
        for e in [
            CameraError::NoCamera,
            CameraError::Busy { context: "x".into(), hresult: 0 },
            CameraError::AccessDenied { context: "x".into(), hresult: 0 },
            CameraError::UnsupportedFormat { context: "x".into(), hresult: 0 },
            CameraError::DeviceLost { context: "x".into(), hresult: None },
            CameraError::Timeout { context: "x".into() },
            CameraError::Other { context: "x".into(), hresult: None, message: "x".into() },
        ] {
            let m = camera_start_error(en, &e);
            assert!(!has_cjk(&m), "English camera message contains Chinese: {m}");
            assert!(!m.contains('\n'), "one line: {m}");
        }
        assert!(core_error(Lang::Zh, &CoreError::NoFace).contains("未检测到人脸"));
        assert!(camera_start_error(Lang::Zh, &CameraError::Busy { context: "x".into(), hresult: 0 }).contains("占用"));
        assert!(engine_failure_message(Lang::Zh, "load model failed").contains("识别组件加载失败"));
        assert!(photo_multiple_faces(Lang::Zh, 2).contains("2 张人脸"));
    }
}
